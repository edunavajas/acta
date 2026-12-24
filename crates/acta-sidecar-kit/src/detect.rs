//! `detect.*`: qué apps de la lista usan el micrófono y si tienen una reunión
//! abierta. Solo emite cambios; la fusión y las esperas las hace la app.
//!
//! Windows y Linux no dan la dirección de las pestañas del navegador, solo el
//! título de cada ventana, que es el de la pestaña activa. Por eso la pestaña
//! de Meet se da por abierta mientras el navegador siga con el micrófono,
//! aunque se cambie de pestaña.

use crate::platform::{AudioProcess, Platform};
use crate::protocol::{Outgoing, wire_event};
use crate::wire::{AppInfoWire, AppRuleWire, DetectSignalEvent, DetectStartArgs, Event, SignalName};
use crate::{matching, teams};
use regex::Regex;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, LazyLock};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, PartialEq, Eq)]
struct Observation {
    app: AppInfoWire,
    mic: bool,
    /// Ventana de llamada (app nativa): su título, si lo tiene.
    window: Option<Option<String>>,
    /// Pestaña de Meet (navegador).
    tab: Option<MeetTab>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MeetTab {
    pub url: String,
    pub title: String,
}

type Snapshot = BTreeMap<String, Observation>;

static ROOM: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)\b([a-z]{3}-[a-z]{4}-[a-z]{3})\b").ok());
static MEET: LazyLock<Option<Regex>> = LazyLock::new(|| Regex::new(r"(?i)^(?:\(\d+\)\s*)?meet\s*(?::|-|–|—)\s*\S").ok());

/// Lo que cada navegador añade al título de la pestaña. Edge pone también el
/// perfil y cuántas pestañas más hay («… y 3 páginas más - Perfil 1: Microsoft Edge»),
/// con un espacio de ancho cero dentro de su nombre.
static BROWSER: LazyLock<Option<Regex>> = LazyLock::new(|| {
    Regex::new(
        r"(?x)
        (?: \s (?: y \s \d+ \s p[áa]ginas? \s m[áa]s | and \s \d+ \s more \s pages? ) )?
        \s [-–—] \s
        (?: (?: [^-–—:]+ : \s | (?: (?: Perfil | Profile ) \s \d+ | Personal | Trabajo | Work ) \s [-–—] \s )? Microsoft\u{200b}? \s Edge
          | (?: Google \s Chrome | Brave | Chromium | Mozilla \s Firefox | Vivaldi | Opera ) (?: \s [-–—] \s .+ )?
        ) $",
    )
    .ok()
});

/// «Meet – abc-defg-hij - Google Chrome» o «Meet: Semanal». La portada
/// («Google Meet») no es una reunión.
pub fn meet_tab(title: &str) -> Option<MeetTab> {
    if !MEET.as_ref()?.is_match(title) {
        return None;
    }
    let room = ROOM.as_ref()?.captures(title).map(|c| c[1].to_lowercase());
    let url = room.map_or_else(|| "https://meet.google.com/".to_owned(), |r| format!("https://meet.google.com/{r}"));
    let title = BROWSER.as_ref()?.replace(title, "");
    Some(MeetTab { url, title: title.into_owned() })
}

fn diff(old: &Snapshot, new: &Snapshot) -> Vec<DetectSignalEvent> {
    let mut out = Vec::new();
    let keys: std::collections::BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for key in keys {
        let (o, n) = (old.get(key), new.get(key));
        let Some(app) = n.or(o).map(|x| &x.app) else { continue };
        let mut signal = |signal, title: Option<String>, url: Option<String>| {
            out.push(DetectSignalEvent { signal, app: app.clone(), window_title: title, url });
        };
        if let (Some(o), Some(n)) = (o, n)
            && (o.app.audio_pids != n.app.audio_pids || o.app.pid != n.app.pid)
        {
            signal(SignalName::AudioPidsChanged, None, None);
        }
        match (o.is_some_and(|o| o.mic), n.is_some_and(|n| n.mic)) {
            (false, true) => signal(SignalName::MicInUse, None, None),
            (true, false) => signal(SignalName::MicReleased, None, None),
            _ => {}
        }
        match (o.and_then(|o| o.window.clone()), n.and_then(|n| n.window.clone())) {
            (None, Some(title)) => signal(SignalName::MeetingWindowOpen, title, None),
            (Some(title), None) => signal(SignalName::MeetingWindowClosed, title, None),
            _ => {}
        }
        match (o.and_then(|o| o.tab.clone()), n.and_then(|n| n.tab.clone())) {
            (before, Some(t)) if before.as_ref().map(|b| &b.url) != Some(&t.url) => {
                signal(SignalName::MeetTabOpen, Some(t.title), Some(t.url));
            }
            (Some(t), None) => signal(SignalName::MeetTabClosed, Some(t.title), Some(t.url)),
            _ => {}
        }
    }
    out
}

/// Junta los procesos de audio de la app de la regla.
fn app_of(rule: &AppRuleWire, processes: &[AudioProcess]) -> Option<(AppInfoWire, bool)> {
    let mine: Vec<&AudioProcess> = processes
        .iter()
        .filter(|p| {
            let mut names = p.aliases.clone();
            names.push(p.app.bundle_id.clone());
            matching::matches(&rule.bundle_id, &names) && !names.iter().any(|n| matching::is_dictation(n))
        })
        .collect();
    let main = mine.iter().find(|p| p.mic_in_use).or(mine.first())?;
    let mut audio_pids: Vec<i32> = mine.iter().flat_map(|p| p.app.audio_pids.iter().copied()).collect();
    audio_pids.sort_unstable();
    audio_pids.dedup();
    let app = AppInfoWire { pid: main.app.pid, bundle_id: rule.bundle_id.clone(), name: main.app.name.clone(), audio_pids };
    Some((app, mine.iter().any(|p| p.mic_in_use)))
}

fn observe(platform: &dyn Platform, args: &DetectStartArgs, previous: &Snapshot) -> Option<Snapshot> {
    let processes = platform.audio_processes().ok()?;
    let mut out = Snapshot::new();
    for rule in args.rules.iter().filter(|r| !matching::is_dictation(&r.bundle_id)) {
        let Some((app, mic)) = app_of(rule, &processes) else { continue };
        let before = previous.get(&rule.bundle_id);
        let mut obs = Observation { app, mic, window: None, tab: None };
        if rule.is_browser {
            let open = platform.windows(obs.app.pid).iter().find_map(|w| meet_tab(&w.title));
            let known = before.and_then(|b| b.tab.clone());
            // Al cambiar de pestaña el título desaparece, pero la reunión sigue.
            obs.tab = if mic { open.or(known) } else { open.filter(|_| known.is_some()) };
        } else if (mic || before.is_some_and(|b| b.window.is_some()))
            && let Some(tree) = platform.ui_tree(obs.app.pid)
        {
            let r = teams::read(&tree);
            obs.window = r.is_meeting.then_some(r.window_title);
        }
        out.insert(rule.bundle_id.clone(), obs);
    }
    Some(out)
}

#[derive(Default)]
pub struct DetectionService {
    running: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

impl DetectionService {
    pub fn start(&mut self, platform: Arc<dyn Platform>, args: DetectStartArgs, out: SyncSender<Outgoing>) -> std::io::Result<()> {
        self.stop();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new().name("detect".into()).spawn({
            let stop = stop.clone();
            move || {
                let poll = Duration::from_millis(u64::from(args.poll_ms.max(250)));
                let mut last = Snapshot::new();
                while !stop.load(Ordering::Relaxed) {
                    let started = Instant::now();
                    // Un fallo puntual no inventa un final de reunión.
                    if let Some(now) = observe(&*platform, &args, &last) {
                        for s in diff(&last, &now) {
                            if out.send(wire_event(&Event::DetectSignal(s))).is_err() {
                                return;
                            }
                        }
                        last = now;
                    }
                    while !stop.load(Ordering::Relaxed) && started.elapsed() < poll {
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })?;
        self.running = Some((stop, worker));
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((stop, worker)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::platform::WindowInfo;
    use crate::services::tests::FakePlatform;

    fn process(exe: &str, pid: i32, mic: bool, parents: &[&str]) -> AudioProcess {
        AudioProcess {
            app: AppInfoWire { pid, bundle_id: exe.into(), name: exe.into(), audio_pids: vec![pid] },
            aliases: parents.iter().map(|s| (*s).to_owned()).collect(),
            mic_in_use: mic,
        }
    }

    fn args() -> DetectStartArgs {
        let rule = |id: &str, is_browser| AppRuleWire { bundle_id: id.into(), platform: "other".into(), is_browser };
        DetectStartArgs {
            rules: vec![rule("ms-teams.exe", false), rule("chrome.exe", true), rule("Typeless.exe", false)],
            meet_url_patterns: vec!["meet.google.com/".into()],
            poll_ms: 1_000,
        }
    }

    fn window(title: &str) -> WindowInfo {
        WindowInfo { id: 1, pid: 1, title: title.into(), width: 800, height: 600 }
    }

    fn step(p: &FakePlatform, last: &mut Snapshot) -> Vec<(SignalName, Option<String>)> {
        let now = observe(p, &args(), last).unwrap();
        let out = diff(last, &now).into_iter().map(|s| (s.signal, s.url.or(s.window_title))).collect();
        *last = now;
        out
    }

    #[test]
    fn titles_of_meet_rooms_and_nothing_else() {
        assert_eq!(meet_tab("Meet – abc-defg-hij - Google Chrome").unwrap().url, "https://meet.google.com/abc-defg-hij");
        let named = meet_tab("Meet: Semanal de producto - Google Chrome").unwrap();
        assert_eq!((named.url.as_str(), named.title.as_str()), ("https://meet.google.com/", "Meet: Semanal de producto"));
        assert_eq!(meet_tab("Google Meet - Google Chrome"), None);
        assert_eq!(meet_tab("Google Meet - Perfil 1: Microsoft\u{200b} Edge"), None);
        assert_eq!(meet_tab("Meeting notes - Google Chrome"), None);
    }

    /// El primero está leído de Edge en un Windows 11 en español.
    #[test]
    fn the_title_loses_whatever_the_browser_adds() {
        for (window, meeting) in [
            ("Meet: Semanal - Perfil 1: Microsoft\u{200b} Edge", "Meet: Semanal"),
            ("Meet: Semanal y 3 páginas más - Personal: Microsoft\u{200b} Edge", "Meet: Semanal"),
            ("Meet: Semanal and 1 more page - Profile 1 - Microsoft\u{200b} Edge", "Meet: Semanal"),
            ("Meet: Plan - fase 2 - Microsoft Edge", "Meet: Plan - fase 2"),
            ("Meet: Semanal - Google Chrome - Edu (Trabajo)", "Meet: Semanal"),
            ("Meet: Semanal — Mozilla Firefox", "Meet: Semanal"),
            ("Meet: Semanal - Brave", "Meet: Semanal"),
            ("Meet: Revisar Google Chrome", "Meet: Revisar Google Chrome"),
        ] {
            assert_eq!(meet_tab(window).unwrap().title, meeting, "{window}");
        }
    }

    #[test]
    fn teams_call_opens_and_closes() {
        let mut p = FakePlatform::default();
        let mut last = Snapshot::new();
        assert!(step(&p, &mut last).is_empty());
        p.processes = vec![process("msedgewebview2.exe", 20, true, &["ms-teams.exe"]), process("Typeless.exe", 9, true, &[])];
        p.tree = Some(vec![crate::teams::tests::meeting()]);
        assert_eq!(
            step(&p, &mut last),
            [(SignalName::MicInUse, None), (SignalName::MeetingWindowOpen, Some("Weekly | Microsoft Teams".into()))]
        );
        assert!(step(&p, &mut last).is_empty(), "solo se emiten cambios");
        p.processes.push(process("ms-teams.exe", 10, false, &[]));
        assert_eq!(step(&p, &mut last), [(SignalName::AudioPidsChanged, None)]);
        p.processes.clear();
        assert_eq!(
            step(&p, &mut last).iter().map(|s| s.0).collect::<Vec<_>>(),
            [SignalName::MicReleased, SignalName::MeetingWindowClosed]
        );
    }

    #[test]
    fn meet_survives_switching_tabs_while_the_microphone_is_open() {
        let mut p = FakePlatform { processes: vec![process("chrome.exe", 5, true, &[])], ..FakePlatform::default() };
        let mut last = Snapshot::new();
        p.windows = vec![window("Meet - abc-defg-hij - Google Chrome")];
        assert_eq!(
            step(&p, &mut last).last().unwrap(),
            &(SignalName::MeetTabOpen, Some("https://meet.google.com/abc-defg-hij".into()))
        );
        p.windows = vec![window("Correo - Google Chrome")];
        assert!(step(&p, &mut last).is_empty(), "otra pestaña delante");
        p.processes[0].mic_in_use = false;
        assert_eq!(step(&p, &mut last).iter().map(|s| s.0).collect::<Vec<_>>(), [SignalName::MicReleased, SignalName::MeetTabClosed]);
    }

    #[test]
    fn a_failed_reading_does_not_end_the_meeting() {
        let p = FakePlatform { audio_fails: true, ..FakePlatform::default() };
        assert!(observe(&p, &args(), &Snapshot::new()).is_none());
    }
}
