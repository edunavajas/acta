//! Ventanas y fotogramas en X11. En Wayland también sirve para las apps que
//! corren sobre XWayland, que son las únicas que se dejan ver.

use crate::processes;
use acta_sidecar_kit::image_ops::{Frame, PixelOrder};
use acta_sidecar_kit::platform::{FrameSource, PlatformResult, ScreenTarget, WindowInfo, err};
use acta_sidecar_kit::wire::ErrorCode;
use anyhow::{Context, Result};
use x11rb::connection::Connection;
use x11rb::protocol::composite::{ConnectionExt as _, Redirect};
use x11rb::protocol::xproto::{Atom, AtomEnum, ConnectionExt as _, Drawable, ImageFormat, MapState, Window};
use x11rb::rust_connection::RustConnection;

const MIN_SIDE: u16 = 120;

struct Atoms {
    client_list: Atom,
    pid: Atom,
    name: Atom,
    utf8: Atom,
}

pub struct Display {
    connection: RustConnection,
    root: Window,
    size: (u16, u16),
    atoms: Atoms,
}

impl Display {
    pub fn open() -> Result<Self> {
        let (connection, screen) = x11rb::connect(None).context("no hay servidor X11")?;
        let screen = &connection.setup().roots[screen];
        let (root, size) = (screen.root, (screen.width_in_pixels, screen.height_in_pixels));
        let atom = |name: &str| -> Result<Atom> { Ok(connection.intern_atom(false, name.as_bytes())?.reply()?.atom) };
        let atoms = Atoms {
            client_list: atom("_NET_CLIENT_LIST")?,
            pid: atom("_NET_WM_PID")?,
            name: atom("_NET_WM_NAME")?,
            utf8: atom("UTF8_STRING")?,
        };
        Ok(Self { connection, root, size, atoms })
    }

    fn numbers(&self, window: Window, property: Atom, kind: AtomEnum) -> Vec<u32> {
        self.connection
            .get_property(false, window, property, kind, 0, 4_096)
            .ok()
            .and_then(|c| c.reply().ok())
            .and_then(|r| r.value32().map(Iterator::collect))
            .unwrap_or_default()
    }

    fn text(&self, window: Window, property: Atom, kind: Atom) -> Option<String> {
        let reply = self.connection.get_property(false, window, property, kind, 0, 1_024).ok()?.reply().ok()?;
        Some(String::from_utf8_lossy(&reply.value).into_owned()).filter(|t| !t.is_empty())
    }

    fn info(&self, window: Window) -> Option<WindowInfo> {
        let pid = *self.numbers(window, self.atoms.pid, AtomEnum::CARDINAL).first()?;
        let visible = self.connection.get_window_attributes(window).ok()?.reply().ok()?.map_state == MapState::VIEWABLE;
        let size = self.connection.get_geometry(window).ok()?.reply().ok()?;
        if visible && (size.width < MIN_SIDE || size.height < MIN_SIDE) {
            return None;
        }
        let title = self
            .text(window, self.atoms.name, self.atoms.utf8)
            .or_else(|| self.text(window, AtomEnum::WM_NAME.into(), AtomEnum::ANY.into()))
            .unwrap_or_default();
        // Minimizada: se conoce el título, pero no hay nada que capturar.
        let (width, height) = if visible { (size.width.into(), size.height.into()) } else { (0, 0) };
        Some(WindowInfo { id: window.into(), pid: pid.cast_signed(), title, width, height })
    }

    pub fn windows(&self) -> Vec<WindowInfo> {
        let mut ids = self.numbers(self.root, self.atoms.client_list, AtomEnum::WINDOW);
        if ids.is_empty() {
            // Sin gestor de ventanas que lleve la lista: las de primer nivel.
            ids = self.connection.query_tree(self.root).ok().and_then(|c| c.reply().ok()).map(|r| r.children).unwrap_or_default();
        }
        ids.into_iter().filter_map(|w| self.info(w)).collect()
    }

    pub fn windows_of(&self, pid: i32) -> Vec<WindowInfo> {
        let processes = processes::snapshot();
        let root = processes.root(pid.cast_unsigned());
        self.windows().into_iter().filter(|w| processes.root(w.pid.cast_unsigned()) == root).collect()
    }

    fn image(&self, drawable: Drawable, width: u16, height: u16) -> Result<Frame> {
        let image = self.connection.get_image(ImageFormat::Z_PIXMAP, drawable, 0, 0, width, height, !0)?.reply()?;
        anyhow::ensure!(matches!(image.depth, 24 | 32), "pantalla de {} bits de color", image.depth);
        let stride = image.data.len() / usize::from(height);
        Frame::from_pixels(width.into(), height.into(), stride, PixelOrder::Bgrx, &image.data).context("imagen de tamaño inesperado")
    }

    /// La ventana entera aunque otra la tape: Composite la guarda aparte.
    fn window_image(&self, window: Window) -> Result<Frame> {
        self.connection.composite_redirect_window(window, Redirect::AUTOMATIC)?.check()?;
        let size = self.connection.get_geometry(window)?.reply()?;
        let pixmap = self.connection.generate_id()?;
        self.connection.composite_name_window_pixmap(window, pixmap)?.check()?;
        let border = size.border_width * 2;
        let frame = self.image(pixmap, size.width + border, size.height + border);
        self.connection.free_pixmap(pixmap)?;
        frame
    }
}

fn choose(windows: Vec<WindowInfo>, hint: Option<&str>) -> Option<WindowInfo> {
    let hint = hint.map(str::to_lowercase).filter(|h| !h.is_empty());
    let hinted = |w: &WindowInfo| hint.as_ref().is_some_and(|h| w.title.to_lowercase().contains(h.as_str()));
    windows.into_iter().filter(|w| w.width > 0).max_by_key(|w| (hinted(w), u64::from(w.width) * u64::from(w.height)))
}

pub struct Capture {
    display: Display,
    target: ScreenTarget,
}

impl Capture {
    pub fn new(display: Display, target: &ScreenTarget) -> PlatformResult<Self> {
        let version = display.connection.composite_query_version(0, 4).map_err(anyhow::Error::from);
        version
            .and_then(|v| Ok(v.reply()?))
            .map_err(|e| err(ErrorCode::Unsupported, format!("el servidor X11 no tiene Composite: {e:#}")))?;
        Ok(Self { display, target: target.clone() })
    }
}

impl FrameSource for Capture {
    fn grab(&mut self) -> PlatformResult<Option<Frame>> {
        if self.target.pid <= 0 {
            let (w, h) = self.display.size;
            return self.display.image(self.display.root, w, h).map(Some).map_err(|e| err(ErrorCode::Internal, format!("{e:#}")));
        }
        let Some(window) = choose(self.display.windows_of(self.target.pid), self.target.title_hint.as_deref()) else {
            return Ok(None);
        };
        let window = u32::try_from(window.id).unwrap_or(0);
        // La ventana puede cerrarse o cambiar de tamaño entre medias.
        Ok(self.display.window_image(window).ok().filter(|f| !f.is_blank()))
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_hinted_window_wins_over_the_biggest() {
        let w = |id, title: &str, side| WindowInfo { id, pid: 1, title: title.into(), width: side, height: side };
        let all = vec![w(1, "Chat", 900), w(2, "Reunión semanal", 300), w(3, "Minimizada", 0)];
        assert_eq!(choose(all.clone(), Some("REUNIÓN")).unwrap().id, 2);
        assert_eq!(choose(all, None).unwrap().id, 1);
    }

    #[test]
    #[ignore = "necesita un servidor X11: lo ejecuta el CI con Xvfb"]
    fn the_whole_screen_can_be_captured() {
        let target = ScreenTarget { pid: 0, bundle_id: String::new(), title_hint: None };
        let frame = Capture::new(Display::open().unwrap(), &target).unwrap().grab().unwrap().unwrap();
        assert!(frame.width >= 640 && frame.rgb.len() == (frame.width * frame.height * 3) as usize);
    }
}
