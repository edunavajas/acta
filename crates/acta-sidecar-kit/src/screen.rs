//! `screen.*`: capturas de lo que se comparte. Port de `ScreenService`
//! (`ScreenShareCapture.swift`) sobre una fuente que se consulta a `fps`:
//!
//! fotograma → JPEG + firmas → anillo de N segundos
//!           → diapositiva nueva y estable → `captures/` + `screen.frame`
//!           → candidata cada `candidate_every_s` mientras se comparte
//!
//! Sin app (`pid` 0) solo se llena el anillo: no hay «alguien comparte».

use crate::image_ops::{FrameRing, RingFrame, SlideDetector, encode, free_name, write_atomic};
use crate::platform::{FrameSource, Platform, PlatformResult, ScreenTarget, err};
use crate::protocol::{Outgoing, now_unix_ms, wire_event};
use crate::wire::{
    CaptureReasonName, ErrorCode, Event, ScreenFrameEvent, ScreenShareStateEvent, ScreenSnapshotArgs, ScreenSnapshotResult,
    ScreenStartArgs,
};
use crate::{lock, teams};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const JPEG_QUALITY: u8 = 80;
const RETRY: Duration = Duration::from_secs(5);
const AX_EVERY: Duration = Duration::from_secs(2);

fn reason_str(r: CaptureReasonName) -> &'static str {
    match r {
        CaptureReasonName::SlideChange => "slide_change",
        CaptureReasonName::Keyword => "keyword",
        CaptureReasonName::LlmPick => "llm_pick",
        CaptureReasonName::Manual => "manual",
        CaptureReasonName::Candidate => "candidate",
    }
}

/// Guarda el fotograma y devuelve su evento.
pub fn save(f: &RingFrame, reason: CaptureReasonName, dir: &str, keyword: Option<String>) -> std::io::Result<ScreenFrameEvent> {
    let stem = match reason {
        CaptureReasonName::Candidate => f.at_unix_ms.to_string(),
        r => format!("{}-{}", f.at_unix_ms, reason_str(r)),
    };
    let path = free_name(Path::new(dir), &stem);
    write_atomic(&path, &f.image.jpeg)?;
    Ok(ScreenFrameEvent {
        path: path.to_string_lossy().into_owned(),
        at_unix_ms: f.at_unix_ms,
        reason,
        phash: format!("{:016x}", f.image.phash),
        width: f.image.width,
        height: f.image.height,
        keyword,
        thumb: Some(f.image.thumb.clone()),
    })
}

/// Lógica de la captura, sin hilos ni reloj.
struct Pipeline {
    args: ScreenStartArgs,
    ring: FrameRing,
    detector: SlideDetector,
    sharing: bool,
    /// Lo que dice accesibilidad. Solo cuenta si alguna vez vio compartir.
    ax_sharing: Option<bool>,
    ax_ever_saw: bool,
    last_candidate_ms: i64,
}

impl Pipeline {
    fn new(args: ScreenStartArgs) -> Self {
        Self {
            ring: FrameRing::new(args.ring_seconds),
            detector: SlideDetector::new(args.phash_threshold, args.stable_frames),
            args,
            sharing: false,
            ax_sharing: None,
            ax_ever_saw: false,
            last_candidate_ms: 0,
        }
    }

    fn on_ax(&mut self, raw: Option<bool>, presenter: Option<String>) -> Option<Event> {
        // Si comparte la propia persona no se guardan capturas (como en macOS).
        let ax = if presenter.as_deref() == Some("") { Some(false) } else { raw };
        self.ax_ever_saw |= ax == Some(true);
        self.ax_sharing = self.ax_ever_saw.then_some(ax.unwrap_or(false));
        let now = self.ax_sharing.filter(|now| *now != self.sharing)?;
        self.sharing = now;
        if !now {
            self.detector.reset();
        }
        let presenter = presenter.filter(|_| now);
        Some(Event::ScreenShareState(ScreenShareStateEvent { sharing: now, presenter, source: "ax".into() }))
    }

    fn on_frame(&mut self, f: RingFrame) -> Vec<Event> {
        let mut out = Vec::new();
        self.ring.push(f.clone());
        if self.args.pid <= 0 || self.ax_sharing == Some(false) {
            return out;
        }
        if self.detector.observe(f.image.phash, &f.image.thumb) {
            if !self.sharing && self.ax_sharing.is_none() {
                self.sharing = true;
                out.push(Event::ScreenShareState(ScreenShareStateEvent { sharing: true, presenter: None, source: "frame".into() }));
            }
            self.save_into(&f, CaptureReasonName::SlideChange, &mut out);
        }
        if self.sharing && f.at_unix_ms - self.last_candidate_ms >= i64::from(self.args.candidate_every_s) * 1_000 {
            self.last_candidate_ms = f.at_unix_ms;
            self.save_into(&f, CaptureReasonName::Candidate, &mut out);
        }
        out
    }

    fn dir(&self, reason: CaptureReasonName) -> &str {
        if reason == CaptureReasonName::Candidate { &self.args.candidates_dir } else { &self.args.out_dir }
    }

    fn save_into(&self, f: &RingFrame, reason: CaptureReasonName, out: &mut Vec<Event>) {
        match save(f, reason, self.dir(reason), None) {
            Ok(ev) => out.push(Event::ScreenFrame(ev)),
            Err(e) => eprintln!("sidecar: no se pudo guardar la captura: {e}"),
        }
    }
}

struct Running {
    pipeline: Arc<Mutex<Pipeline>>,
    stop: Arc<AtomicBool>,
    worker: JoinHandle<()>,
}

#[derive(Default)]
pub struct ScreenService {
    running: Option<Running>,
}

impl ScreenService {
    pub fn start(&mut self, platform: Arc<dyn Platform>, args: ScreenStartArgs, out: SyncSender<Outgoing>) -> PlatformResult<()> {
        self.stop();
        if args.format != "jpeg" {
            return Err(err(ErrorCode::InvalidArgs, "only jpeg is supported"));
        }
        for dir in [&args.out_dir, &args.candidates_dir] {
            std::fs::create_dir_all(dir).map_err(|e| err(ErrorCode::Internal, format!("{dir}: {e}")))?;
        }
        let target = ScreenTarget { pid: args.pid, bundle_id: args.bundle_id.clone(), title_hint: args.window_title_hint.clone() };
        let source = platform.open_screen(&target)?;
        let pipeline = Arc::new(Mutex::new(Pipeline::new(args)));
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new()
            .name("screen".into())
            .spawn({
                let (pipeline, stop) = (pipeline.clone(), stop.clone());
                move || run(&*platform, source, &target, &pipeline, &stop, &out)
            })
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        self.running = Some(Running { pipeline, stop, worker });
        Ok(())
    }

    pub fn snapshot(&self, args: ScreenSnapshotArgs) -> PlatformResult<ScreenSnapshotResult> {
        let running = self.running.as_ref().ok_or_else(|| err(ErrorCode::NotFound, "screen capture not running"))?;
        let p = lock(&running.pipeline);
        let Some(f) = p.ring.nearest(args.at_unix_ms) else { return Ok(ScreenSnapshotResult { frame: None }) };
        let frame = save(f, args.reason, p.dir(args.reason), args.keyword).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        Ok(ScreenSnapshotResult { frame: Some(frame) })
    }

    pub fn stop(&mut self) {
        if let Some(r) = self.running.take() {
            r.stop.store(true, Ordering::Relaxed);
            let _ = r.worker.join();
        }
    }
}

fn run(
    platform: &dyn Platform,
    source: Box<dyn FrameSource>,
    target: &ScreenTarget,
    pipeline: &Mutex<Pipeline>,
    stop: &AtomicBool,
    out: &SyncSender<Outgoing>,
) {
    let (every, max_width) = {
        let p = lock(pipeline);
        (Duration::from_secs_f32(1.0 / p.args.fps.clamp(0.1, 30.0)), p.args.max_width)
    };
    let mut source = Some(source);
    let mut next_ax = Instant::now();
    let mut next_open = Instant::now();
    let mut last_error = String::new();
    while !stop.load(Ordering::Relaxed) {
        let started = Instant::now();
        let mut events = Vec::new();
        if target.pid > 0 && started >= next_ax {
            next_ax = started + AX_EVERY;
            if let Some(windows) = platform.ui_tree(target.pid) {
                let r = teams::read(&windows);
                let sharing = r.is_meeting.then(|| r.sharing.unwrap_or(false));
                events.extend(lock(pipeline).on_ax(sharing, r.presenter));
            }
        }
        if source.is_none() && started >= next_open {
            next_open = started + RETRY;
            source = platform.open_screen(target).ok();
        }
        match source.as_mut().map(|s| s.grab()) {
            Some(Ok(Some(frame))) => {
                if let Some(image) = encode(frame, max_width, JPEG_QUALITY) {
                    events.extend(lock(pipeline).on_frame(RingFrame { at_unix_ms: now_unix_ms(), image }));
                }
                last_error.clear();
            }
            Some(Err(e)) => {
                // Ventana cerrada o minimizada: se vuelve a buscar cada 5 s.
                if e.message != last_error {
                    eprintln!("sidecar: captura de pantalla: {}; se reintenta", e.message);
                    last_error = e.message;
                }
                source = None;
                next_open = started + RETRY;
            }
            Some(Ok(None)) | None => {}
        }
        for e in events {
            if out.send(wire_event(&e)).is_err() {
                return;
            }
        }
        while !stop.load(Ordering::Relaxed) && started.elapsed() < every {
            std::thread::sleep(Duration::from_millis(50).min(every));
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::image_ops::tests::slide;

    fn args(dir: &Path, pid: i32) -> ScreenStartArgs {
        ScreenStartArgs {
            session_id: "s".into(),
            pid,
            bundle_id: "ms-teams.exe".into(),
            window_title_hint: None,
            out_dir: dir.join("captures").to_string_lossy().into_owned(),
            candidates_dir: dir.join("candidates").to_string_lossy().into_owned(),
            fps: 1.0,
            phash_threshold: 10,
            stable_frames: 2,
            candidate_every_s: 30,
            ring_seconds: 20,
            max_width: 640,
            format: "jpeg".into(),
        }
    }

    fn frame(at: i64, seed: u32) -> RingFrame {
        RingFrame { at_unix_ms: at, image: encode(slide(seed), 640, 80).unwrap() }
    }

    fn reasons(events: &[Event]) -> Vec<&'static str> {
        events
            .iter()
            .map(|e| match e {
                Event::ScreenShareState(s) if s.sharing => "sharing",
                Event::ScreenShareState(_) => "not_sharing",
                Event::ScreenFrame(f) => reason_str(f.reason),
                _ => "?",
            })
            .collect()
    }

    #[test]
    fn a_stable_slide_is_saved_with_its_signature() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Pipeline::new(args(dir.path(), 7));
        assert!(p.on_frame(frame(100_000, 1)).is_empty());
        let events = p.on_frame(frame(101_000, 1));
        assert_eq!(reasons(&events), ["sharing", "slide_change", "candidate"]);
        let Event::ScreenFrame(f) = &events[1] else { panic!("{events:?}") };
        assert!(f.path.ends_with("101000-slide_change.jpg"), "{}", f.path);
        assert!(std::fs::metadata(&f.path).unwrap().len() > 1_000);
        assert_eq!(f.thumb.as_ref().map(String::len), Some(4_608));
        p.on_frame(frame(102_000, 2));
        assert_eq!(reasons(&p.on_frame(frame(103_000, 2))), ["slide_change"]);
    }

    #[test]
    fn accessibility_decides_once_it_has_seen_someone_share() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Pipeline::new(args(dir.path(), 7));
        assert_eq!(p.on_ax(Some(false), None), None, "aún no se fía");
        assert_eq!(reasons(p.on_ax(Some(true), Some("Ana".into())).as_slice()), ["sharing"]);
        p.on_frame(frame(1_000, 1));
        assert!(reasons(&p.on_frame(frame(2_000, 1))).contains(&"slide_change"));
        assert_eq!(reasons(p.on_ax(Some(false), None).as_slice()), ["not_sharing"]);
        p.on_frame(frame(3_000, 2));
        assert!(p.on_frame(frame(4_000, 2)).is_empty(), "nadie comparte");
        assert_eq!(p.on_ax(Some(true), Some(String::new())), None, "lo que comparte uno mismo no cuenta");
    }

    #[test]
    fn a_manual_recording_only_keeps_the_ring_for_the_button() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = Pipeline::new(args(dir.path(), 0));
        for s in 0..5 {
            assert!(p.on_frame(frame(s * 1_000, 1)).is_empty());
        }
        assert!(p.ring.nearest(4_000).is_some());
    }
}
