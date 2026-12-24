//! Capturas en Wayland. Ninguna app puede mirar la pantalla por su cuenta: el
//! escritorio pregunta a la persona qué pantalla o ventana comparte (portal
//! ScreenCast) y entrega la imagen por PipeWire. Con el «restore token» la
//! pregunta sale una sola vez.

use acta_sidecar_kit::image_ops::{Frame, PixelOrder, write_atomic};
use acta_sidecar_kit::lock;
use acta_sidecar_kit::platform::{FrameSource, PlatformResult, err};
use acta_sidecar_kit::wire::ErrorCode;
use anyhow::{Context, Result};
use ashpd::desktop::screencast::{CursorMode, Screencast, SelectSourcesOptions, SourceType};
use ashpd::desktop::{PersistMode, Session};
use futures::executor::block_on;
use pipewire as pw;
use pw::spa::param::format::{FormatProperties, MediaSubtype, MediaType};
use pw::spa::param::video::{VideoFormat, VideoInfoRaw};
use pw::spa::pod::{Pod, object, property, serialize::PodSerializer};
use pw::spa::utils::{Direction, Fraction, Rectangle, SpaTypes};
use std::os::fd::OwnedFd;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

/// Las diapositivas no necesitan más: convertir cada fotograma gastaría CPU.
const EVERY: Duration = Duration::from_millis(400);

fn token_file() -> Option<PathBuf> {
    let data = std::env::var_os("ACTA_DATA_DIR").filter(|d| !d.is_empty()).map(PathBuf::from);
    Some(data.or_else(|| dirs::data_dir().map(|d| d.join("acta")))?.join("screen-portal.token"))
}

fn token() -> Option<String> {
    std::fs::read_to_string(token_file()?).ok().map(|t| t.trim().to_owned()).filter(|t| !t.is_empty())
}

pub fn has_token() -> bool {
    token().is_some()
}

async fn ask() -> Result<(Session<Screencast>, u32, OwnedFd)> {
    let portal = Screencast::new().await.context("el escritorio no tiene el portal ScreenCast")?;
    let session = portal.create_session(Default::default()).await?;
    let saved = token();
    let options = SelectSourcesOptions::default()
        .set_cursor_mode(CursorMode::HIDDEN)
        .set_sources(SourceType::MONITOR | SourceType::WINDOW)
        .set_multiple(false)
        .set_persist_mode(PersistMode::ExplicitlyRevoked)
        .set_restore_token(saved.as_deref());
    portal.select_sources(&session, options).await?;
    let answer = portal.start(&session, None, Default::default()).await?.response()?;
    let node = answer.streams().first().context("no se eligió ninguna pantalla")?.pipe_wire_node_id();
    // El token sirve una vez: cada respuesta trae el siguiente.
    if let (Some(new), Some(file)) = (answer.restore_token(), token_file()) {
        if let Some(dir) = file.parent() {
            std::fs::create_dir_all(dir)?;
        }
        write_atomic(&file, new.as_bytes())?;
    }
    let remote = portal.open_pipe_wire_remote(&session, Default::default()).await?;
    Ok((session, node, remote))
}

struct Quit;

struct Stream {
    session: Session<Screencast>,
    latest: Arc<Mutex<Option<Frame>>>,
    failure: Arc<Mutex<Option<String>>>,
    quit: pw::channel::Sender<Quit>,
    worker: Option<JoinHandle<()>>,
}

pub fn open() -> Result<Box<dyn FrameSource>> {
    let (session, node, remote) = block_on(ask())?;
    let (quit, receiver) = pw::channel::channel::<Quit>();
    let (latest, failure) = (Arc::new(Mutex::new(None)), Arc::new(Mutex::new(None)));
    let worker = std::thread::Builder::new().name("pipewire".into()).spawn({
        let (latest, failure) = (latest.clone(), failure.clone());
        move || {
            if let Err(e) = receive(node, remote, receiver, latest, failure.clone()) {
                *lock(&failure) = Some(e.to_string());
            }
        }
    })?;
    Ok(Box::new(Stream { session, latest, failure, quit, worker: Some(worker) }))
}

impl FrameSource for Stream {
    fn grab(&mut self) -> PlatformResult<Option<Frame>> {
        if let Some(e) = lock(&self.failure).clone() {
            return Err(err(ErrorCode::Internal, format!("PipeWire: {e}")));
        }
        // Wayland solo manda fotogramas cuando algo cambia: vale el último.
        Ok(lock(&self.latest).clone())
    }
}

impl Drop for Stream {
    fn drop(&mut self) {
        let _ = self.quit.send(Quit);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
        let _ = block_on(self.session.close());
    }
}

fn order(format: VideoFormat) -> Option<PixelOrder> {
    match format {
        VideoFormat::BGRx | VideoFormat::BGRA => Some(PixelOrder::Bgrx),
        VideoFormat::RGBx | VideoFormat::RGBA => Some(PixelOrder::Rgbx),
        VideoFormat::BGR => Some(PixelOrder::Bgr),
        VideoFormat::RGB => Some(PixelOrder::Rgb),
        _ => None,
    }
}

fn formats() -> Result<Vec<u8>> {
    let format = object!(
        SpaTypes::ObjectParamFormat,
        pw::spa::param::ParamType::EnumFormat,
        property!(FormatProperties::MediaType, Id, MediaType::Video),
        property!(FormatProperties::MediaSubtype, Id, MediaSubtype::Raw),
        property!(
            FormatProperties::VideoFormat,
            Choice,
            Enum,
            Id,
            VideoFormat::BGRx,
            VideoFormat::BGRx,
            VideoFormat::BGRA,
            VideoFormat::RGBx,
            VideoFormat::RGBA,
            VideoFormat::BGR,
            VideoFormat::RGB,
        ),
        property!(
            FormatProperties::VideoSize,
            Choice,
            Range,
            Rectangle,
            Rectangle { width: 1920, height: 1080 },
            Rectangle { width: 1, height: 1 },
            Rectangle { width: 16_384, height: 16_384 }
        ),
        property!(
            FormatProperties::VideoFramerate,
            Choice,
            Range,
            Fraction,
            Fraction { num: 5, denom: 1 },
            Fraction { num: 0, denom: 1 },
            Fraction { num: 240, denom: 1 }
        ),
    );
    let bytes = PodSerializer::serialize(std::io::Cursor::new(Vec::new()), &pw::spa::pod::Value::Object(format))
        .map_err(|e| anyhow::anyhow!("formato de vídeo: {e:?}"))?;
    Ok(bytes.0.into_inner())
}

fn receive(
    node: u32,
    remote: OwnedFd,
    quit: pw::channel::Receiver<Quit>,
    latest: Arc<Mutex<Option<Frame>>>,
    failure: Arc<Mutex<Option<String>>>,
) -> Result<()> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None)?;
    let context = pw::context::ContextRc::new(&mainloop, None)?;
    let core = context.connect_fd_rc(remote, None)?;
    let _quit = quit.attach(mainloop.loop_(), {
        let mainloop = mainloop.clone();
        move |_| mainloop.quit()
    });
    let stream = pw::stream::StreamBox::new(
        &core,
        "acta",
        pw::properties::properties! {
            *pw::keys::MEDIA_TYPE => "Video",
            *pw::keys::MEDIA_CATEGORY => "Capture",
            *pw::keys::MEDIA_ROLE => "Screen",
        },
    )?;
    let _listener = stream
        .add_local_listener_with_user_data((VideoInfoRaw::default(), None::<Instant>))
        .state_changed(move |_, _, _, new| {
            if let pw::stream::StreamState::Error(e) = new {
                *lock(&failure) = Some(e);
            }
        })
        .param_changed(|_, (info, _), id, param| {
            if let Some(param) = param.filter(|_| id == pw::spa::param::ParamType::Format.as_raw())
                && let Err(e) = info.parse(param)
            {
                eprintln!("acta-linux: formato de PipeWire: {e:?}");
            }
        })
        .process(move |stream, (info, last)| {
            let Some(mut buffer) = stream.dequeue_buffer() else { return };
            if last.is_some_and(|l| l.elapsed() < EVERY) {
                return;
            }
            let Some(data) = buffer.datas_mut().first_mut() else { return };
            let (stride, offset) = (data.chunk().stride().unsigned_abs() as usize, data.chunk().offset() as usize);
            let size = info.size();
            let frame = order(info.format()).zip(data.data()).and_then(|(order, bytes)| {
                Frame::from_pixels(size.width, size.height, stride, order, bytes.get(offset..)?)
            });
            if let Some(frame) = frame {
                *last = Some(Instant::now());
                *lock(&latest) = Some(frame);
            }
        })
        .register()?;
    let bytes = formats()?;
    let mut params = [Pod::from_bytes(&bytes).context("formato de vídeo")?];
    stream.connect(
        Direction::Input,
        Some(node),
        pw::stream::StreamFlags::AUTOCONNECT | pw::stream::StreamFlags::MAP_BUFFERS,
        &mut params,
    )?;
    mainloop.run();
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_formats_that_can_be_read_are_offered() {
        assert_eq!(order(VideoFormat::BGRx), Some(PixelOrder::Bgrx));
        assert_eq!(order(VideoFormat::RGB), Some(PixelOrder::Rgb));
        assert_eq!(order(VideoFormat::NV12), None);
        assert!(Pod::from_bytes(&formats().unwrap()).is_some());
    }

    #[test]
    #[ignore = "necesita un portal ScreenCast: lo ejecuta el CI con scripts/e2e/portal.sh"]
    fn the_desktop_hands_over_the_screen() {
        let mut stream = open().unwrap();
        let end = Instant::now() + Duration::from_secs(20);
        let mut frame = None;
        while frame.is_none() && Instant::now() < end {
            std::thread::sleep(Duration::from_millis(200));
            frame = stream.grab().unwrap();
        }
        let frame = frame.unwrap();
        println!("captura por el portal: {}x{}", frame.width, frame.height);
        assert!(frame.width >= 640 && frame.rgb.len() == (frame.width * frame.height * 3) as usize);
        // La pantalla de prueba es verde: la imagen que llega es la suya.
        let middle = frame.rgb.len() / 6 * 3 + (frame.width as usize / 2) * 3;
        let color = &frame.rgb[middle..middle + 3];
        assert!(color[0] < 8 && color[1].abs_diff(170) < 8 && color[2] < 8, "{color:?}");
        assert!(has_token(), "la próxima vez no se vuelve a preguntar");
    }
}
