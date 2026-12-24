//! Reparte los comandos del protocolo que no son de captura de audio. Los que
//! tardan (transcribir, diálogos del sistema, iconos) van en su propio hilo
//! para que `capture.*` conteste siempre al momento.

use crate::clipboard::ClipboardService;
use crate::detect::DetectionService;
use crate::platform::{Platform, PlatformResult, err};
use crate::protocol::{Outgoing, ResponseLine, now_unix_ms, wire_event};
use crate::screen::ScreenService;
use crate::session::Services;
use crate::speakers::SpeakersService;
use crate::speech::{SpeechEngine, SpeechService};
use crate::wire::{
    AppsInstalledResult, AppsListResult, Command, ErrorCode, Event, MeetingTitlesResult, PermissionsChangedEvent,
    PermissionsRequestResult, PermissionsStatusResult, ProtocolError,
};
use crate::{lock, teams};
use serde::Serialize;
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Mutex};

pub struct KitServices {
    platform: Arc<dyn Platform>,
    speech: Arc<SpeechService>,
    detection: DetectionService,
    speakers: SpeakersService,
    clipboard: ClipboardService,
    /// Compartido: abrir la pantalla puede esperar a un diálogo del sistema.
    screen: Arc<Mutex<ScreenService>>,
}

/// Responde a la petición `id` con el resultado o el error.
fn reply<T: Serialize>(out: &SyncSender<Outgoing>, id: u64, result: PlatformResult<T>) {
    let (ok, result, error) = match result.map(|r| serde_json::to_value(r)) {
        Ok(Ok(serde_json::Value::Null)) => (true, Some(serde_json::json!({})), None),
        Ok(Ok(v)) => (true, Some(v), None),
        Ok(Err(e)) => (false, None, Some(err(ErrorCode::Internal, e.to_string()))),
        Err(e) => (false, None, Some(e)),
    };
    let line = serde_json::json!({ "type": "response", "id": id, "ok": ok, "result": result, "error": error });
    let line = serde_json::from_value::<ResponseLine>(line);
    if let Ok(line) = line {
        let _ = out.send(Outgoing::Response(line));
    }
}

/// Lo mismo, en un hilo aparte.
fn spawn<T: Serialize>(out: &SyncSender<Outgoing>, id: u64, work: impl FnOnce() -> PlatformResult<T> + Send + 'static) {
    let worker_out = out.clone();
    let spawned = std::thread::Builder::new().name("job".into()).spawn(move || reply(&worker_out, id, work()));
    if let Err(e) = spawned {
        reply::<()>(out, id, Err(err(ErrorCode::Internal, e.to_string())));
    }
}

fn io(e: std::io::Error) -> ProtocolError {
    err(ErrorCode::Internal, e.to_string())
}

impl KitServices {
    pub fn new(platform: Arc<dyn Platform>, engine: Arc<dyn SpeechEngine>) -> Self {
        Self {
            platform,
            speech: Arc::new(SpeechService::new(engine)),
            detection: DetectionService::default(),
            speakers: SpeakersService::default(),
            clipboard: ClipboardService::default(),
            screen: Arc::default(),
        }
    }
}

impl Services for KitServices {
    fn capabilities(&self) -> Vec<String> {
        ["mic_choice", "retarget", "detect", "speakers", "screen", "clipboard", "permissions", "asr", "diarize", "live"]
            .map(str::to_owned)
            .to_vec()
    }

    fn handle(&mut self, id: u64, command: Command, out: &SyncSender<Outgoing>) {
        let p = self.platform.clone();
        let speech = self.speech.clone();
        let events = out.clone();
        match command {
            Command::DevicesList => spawn(out, id, move || p.devices()),
            Command::AppsList => {
                spawn(out, id, move || Ok(AppsListResult { apps: p.audio_processes()?.into_iter().map(|a| a.app).collect() }));
            }
            Command::PermissionsStatus => {
                spawn(out, id, move || Ok(PermissionsStatusResult { permissions: p.permissions() }));
            }
            Command::PermissionsRequest(a) => spawn(out, id, move || {
                let status = p.request_permission(a.kind)?;
                let _ = events.send(wire_event(&Event::PermissionsChanged(PermissionsChangedEvent { kind: a.kind, status })));
                Ok(PermissionsRequestResult { status })
            }),
            Command::SystemProfile => spawn(out, id, move || Ok(p.profile())),
            Command::AppsInstalled(a) => spawn(out, id, move || {
                Ok(AppsInstalledResult { apps: p.installed_apps(std::path::Path::new(&a.icons_dir), a.icon_px)? })
            }),
            Command::MeetingTitles(a) => spawn(out, id, move || {
                let mut titles: Vec<String> = Vec::new();
                titles.extend(p.ui_tree(a.pid).and_then(|t| teams::read(&t).window_title));
                titles.extend(p.windows(a.pid).into_iter().map(|w| w.title));
                let mut seen = std::collections::BTreeSet::new();
                titles.retain(|t| !t.trim().is_empty() && seen.insert(t.clone()));
                Ok(MeetingTitlesResult { titles })
            }),
            Command::CalendarEvents(a) => spawn(out, id, move || p.calendar(&a)),
            Command::DetectStart(a) => reply(out, id, self.detection.start(p, a, events).map_err(io)),
            Command::DetectStop => {
                self.detection.stop();
                reply(out, id, Ok(()));
            }
            Command::SpeakersWatch(a) => reply(out, id, self.speakers.watch(p, a, events).map_err(io)),
            Command::SpeakersUnwatch => {
                self.speakers.unwatch();
                reply(out, id, Ok(()));
            }
            Command::ClipboardStart(a) => reply(out, id, self.clipboard.start(&*p, a, events)),
            Command::ClipboardStop => {
                self.clipboard.stop();
                reply(out, id, Ok(()));
            }
            Command::ScreenStart(a) => {
                let screen = self.screen.clone();
                spawn(out, id, move || lock(&screen).start(p, a, events));
            }
            Command::ScreenSnapshot(a) => {
                let screen = self.screen.clone();
                spawn(out, id, move || lock(&screen).snapshot(a));
            }
            Command::ScreenStop => {
                let screen = self.screen.clone();
                spawn(out, id, move || {
                    lock(&screen).stop();
                    Ok(())
                });
            }
            Command::AsrTranscribe(a) => spawn(out, id, move || speech.transcribe(&a, &events)),
            Command::DiarizeRun(a) => spawn(out, id, move || speech.diarize(&a, &events)),
            Command::VoiceprintEmbed(a) => spawn(out, id, move || speech.embed(&a, &events)),
            Command::AsrLiveStart(a) => spawn(out, id, move || speech.live_start(a, events)),
            Command::AsrLiveStop => {
                self.speech.live_stop();
                reply(out, id, Ok(()));
            }
            Command::ModelsStatus => reply(out, id, Ok(self.speech.models_status())),
            Command::ModelsDownload(a) => reply(out, id, speech.download(&a.name, events)),
            Command::JobCancel(a) => reply(out, id, self.speech.cancel(&a.job_id)),
            // Los atiende la sesión antes de llegar aquí.
            Command::Hello(_)
            | Command::Shutdown
            | Command::CaptureStart(_)
            | Command::CapturePause
            | Command::CaptureResume
            | Command::CaptureStop
            | Command::CaptureRetarget(_) => {
                reply::<()>(out, id, Err(err(ErrorCode::Internal, "capture command outside the session")));
            }
        }
    }

    fn stop(&mut self) {
        self.speech.cancel_all();
        self.speech.live_stop();
        self.detection.stop();
        self.speakers.unwatch();
        self.clipboard.stop();
        // Si alguien está contestando a un diálogo del sistema no se espera.
        if let Ok(mut screen) = self.screen.try_lock() {
            screen.stop();
        }
    }
}

/// Aviso con hora, para `log`.
pub fn log_event(level: &str, message: impl Into<String>) -> Outgoing {
    let _ = now_unix_ms();
    wire_event(&Event::Log(crate::wire::LogEvent { level: level.into(), message: message.into() }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use crate::ax::AxNode;
    use crate::image_ops::Frame;
    use crate::platform::{AudioProcess, ClipboardWatch, FrameSource, ScreenTarget, WindowInfo};
    use crate::speech::tests::FakeEngine;
    use crate::wire::*;
    use std::path::Path;
    use std::sync::mpsc::{Receiver, sync_channel};
    use std::time::Duration;

    #[derive(Default)]
    pub(crate) struct FakePlatform {
        pub processes: Vec<AudioProcess>,
        pub audio_fails: bool,
        pub windows: Vec<WindowInfo>,
        pub tree: Option<Vec<AxNode>>,
    }

    struct Slides(u32);
    impl FrameSource for Slides {
        fn grab(&mut self) -> PlatformResult<Option<Frame>> {
            Ok(Some(crate::image_ops::tests::slide(self.0)))
        }
    }
    struct OneClip(bool);
    impl ClipboardWatch for OneClip {
        fn poll(&mut self) -> PlatformResult<Option<Frame>> {
            Ok(std::mem::take(&mut self.0).then(|| crate::image_ops::tests::slide(3)))
        }
    }

    impl Platform for FakePlatform {
        fn name(&self) -> &'static str {
            "fake"
        }
        fn devices(&self) -> PlatformResult<DevicesListResult> {
            let mic = DeviceWire { uid: "m1".into(), name: "Micro".into(), is_default: true, transport: "usb".into() };
            Ok(DevicesListResult { inputs: vec![mic], outputs: vec![] })
        }
        fn audio_processes(&self) -> PlatformResult<Vec<AudioProcess>> {
            if self.audio_fails { Err(err(ErrorCode::Internal, "x")) } else { Ok(self.processes.clone()) }
        }
        fn windows(&self, _pid: i32) -> Vec<WindowInfo> {
            self.windows.clone()
        }
        fn ui_tree(&self, _pid: i32) -> Option<Vec<AxNode>> {
            self.tree.clone()
        }
        fn open_screen(&self, _t: &ScreenTarget) -> PlatformResult<Box<dyn FrameSource>> {
            Ok(Box::new(Slides(1)))
        }
        fn permissions(&self) -> Vec<PermissionEntry> {
            vec![PermissionEntry { kind: PermissionName::Microphone, status: PermissionStatusName::Granted, target: None }]
        }
        fn request_permission(&self, _k: PermissionName) -> PlatformResult<PermissionStatusName> {
            Ok(PermissionStatusName::Granted)
        }
        fn profile(&self) -> SystemProfileResult {
            SystemProfileResult { full_name: Some("Ana".into()), preferred_languages: vec!["es-ES".into()] }
        }
        fn installed_apps(&self, _d: &Path, _px: u32) -> PlatformResult<Vec<InstalledAppWire>> {
            Ok(vec![])
        }
        fn clipboard(&self) -> PlatformResult<Box<dyn ClipboardWatch>> {
            Ok(Box::new(OneClip(true)))
        }
    }

    struct Harness {
        services: KitServices,
        out: SyncSender<Outgoing>,
        rx: Receiver<Outgoing>,
    }

    impl Harness {
        fn new(p: FakePlatform) -> Self {
            let (out, rx) = sync_channel(256);
            Self { services: KitServices::new(Arc::new(p), Arc::new(FakeEngine::default())), out, rx }
        }
        /// Manda el comando y espera su respuesta; devuelve también los eventos previos.
        fn call(&mut self, id: u64, command: Command) -> (Response, Vec<Event>) {
            self.services.handle(id, command, &self.out);
            let mut events = Vec::new();
            loop {
                match self.next() {
                    Incoming::Response(r) if r.id == id => return (r, events),
                    Incoming::Response(r) => panic!("respuesta inesperada {r:?}"),
                    Incoming::Event(e) => events.push(e.event),
                }
            }
        }
        /// Lo que leería la app: la línea se parsea con los tipos del contrato.
        fn next(&self) -> Incoming {
            let line = self.rx.recv_timeout(Duration::from_secs(10)).unwrap().to_line().unwrap();
            serde_json::from_str(&line).unwrap()
        }
    }

    #[test]
    fn answers_have_the_types_the_app_expects() {
        let mut h = Harness::new(FakePlatform::default());
        let ok = |r: Response| {
            assert!(r.ok, "{r:?}");
            r.result.unwrap()
        };
        let devices: DevicesListResult = serde_json::from_value(ok(h.call(1, Command::DevicesList).0)).unwrap();
        assert_eq!(devices.inputs[0].uid, "m1");
        let perms: PermissionsStatusResult = serde_json::from_value(ok(h.call(2, Command::PermissionsStatus).0)).unwrap();
        assert_eq!(perms.permissions.len(), 1);
        let profile: SystemProfileResult = serde_json::from_value(ok(h.call(3, Command::SystemProfile).0)).unwrap();
        assert_eq!(profile.full_name.as_deref(), Some("Ana"));
        let (r, events) =
            h.call(4, Command::PermissionsRequest(PermissionsRequestArgs { kind: PermissionName::Microphone, target: None }));
        assert!(r.ok);
        assert!(matches!(events[..], [Event::PermissionsChanged(_)]));
        let cal = Command::CalendarEvents(CalendarEventsArgs { from_unix_ms: 0, to_unix_ms: 1, request_access: false });
        let cal: CalendarEventsResult = serde_json::from_value(ok(h.call(5, cal).0)).unwrap();
        assert_eq!(cal.access, "unsupported", "se dice, no se calla");
        assert_eq!(ok(h.call(6, Command::DetectStop).0), serde_json::json!({}));
    }

    #[test]
    fn meeting_titles_join_the_call_window_and_the_rest_without_repeats() {
        let w = |t: &str| WindowInfo { id: 1, pid: 1, title: t.into(), width: 1, height: 1 };
        let mut h = Harness::new(FakePlatform {
            windows: vec![w("Weekly | Microsoft Teams"), w("Chat"), w(" ")],
            tree: Some(vec![crate::teams::tests::meeting()]),
            ..FakePlatform::default()
        });
        let (r, _) = h.call(1, Command::MeetingTitles(MeetingTitlesArgs { pid: 1, bundle_id: "ms-teams.exe".into() }));
        let r: MeetingTitlesResult = serde_json::from_value(r.result.unwrap()).unwrap();
        assert_eq!(r.titles, ["Weekly | Microsoft Teams", "Chat"]);
    }

    #[test]
    fn screen_and_clipboard_write_files_and_tell_the_app() {
        let dir = tempfile::tempdir().unwrap();
        let path = |s: &str| dir.path().join(s).to_string_lossy().into_owned();
        let mut h = Harness::new(FakePlatform::default());
        let start = Command::ScreenStart(ScreenStartArgs {
            session_id: "s".into(),
            pid: 4,
            bundle_id: "x".into(),
            window_title_hint: None,
            out_dir: path("captures"),
            candidates_dir: path("candidates"),
            fps: 20.0,
            phash_threshold: 10,
            stable_frames: 2,
            candidate_every_s: 30,
            ring_seconds: 20,
            max_width: 640,
            format: "jpeg".into(),
        });
        let (r, mut events) = h.call(1, start);
        assert!(r.ok, "{r:?}");
        while !events.iter().any(|e| matches!(e, Event::ScreenFrame(f) if f.reason == CaptureReasonName::SlideChange)) {
            if let Incoming::Event(e) = h.next() {
                events.push(e.event);
            }
        }
        let at = crate::protocol::now_unix_ms();
        let snap = Command::ScreenSnapshot(ScreenSnapshotArgs { reason: CaptureReasonName::Manual, at_unix_ms: at, keyword: None });
        let snap: ScreenSnapshotResult = serde_json::from_value(h.call(2, snap).0.result.unwrap()).unwrap();
        assert!(Path::new(&snap.frame.unwrap().path).exists());
        assert!(h.call(3, Command::ScreenStop).0.ok);
        h.call(4, Command::ClipboardStart(ClipboardStartArgs { out_dir: path("clips"), max_width: 640 }));
        let Incoming::Event(e) = h.next() else { panic!() };
        assert!(matches!(e.event, Event::ClipboardImage(f) if Path::new(&f.path).exists()));
        assert!(h.call(5, Command::ClipboardStop).0.ok);
    }
}
