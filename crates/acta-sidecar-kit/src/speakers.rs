//! `speakers.*`: roster y hablante activo de Teams, una lectura por segundo.
//! Solo emite cambios. Si no se puede leer durante 30 s se avisa una vez.

use crate::platform::Platform;
use crate::protocol::{Outgoing, wire_event};
use crate::teams::{self, RosterEntry};
use crate::wire::{
    Event, ParticipantWire, PermissionName, PermissionStatusName, PermissionsChangedEvent, SpeakersActiveEvent,
    SpeakersRosterEvent, SpeakersWatchArgs,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

const EVERY: Duration = Duration::from_secs(1);
const WARN_AFTER: Duration = Duration::from_secs(30);

#[derive(Default)]
struct Watcher {
    roster: Vec<RosterEntry>,
    active: Vec<String>,
}

impl Watcher {
    fn on_reading(&mut self, pid: i32, r: teams::TeamsReading) -> Vec<Event> {
        let mut out = Vec::new();
        if !r.is_meeting {
            return out;
        }
        if !r.roster.is_empty() && r.roster != self.roster {
            let participants =
                r.roster.iter().map(|e| ParticipantWire { name: e.name.clone(), is_self: e.is_self, muted: e.muted }).collect();
            out.push(Event::SpeakersRoster(SpeakersRosterEvent { pid, participants }));
            self.roster = r.roster;
        }
        if r.active != self.active {
            out.push(Event::SpeakersActive(SpeakersActiveEvent { pid, names: r.active.clone() }));
            self.active = r.active;
        }
        out
    }
}

#[derive(Default)]
pub struct SpeakersService {
    running: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

impl SpeakersService {
    pub fn watch(&mut self, platform: Arc<dyn Platform>, args: SpeakersWatchArgs, out: SyncSender<Outgoing>) -> std::io::Result<()> {
        self.unwatch();
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new().name("speakers".into()).spawn({
            let stop = stop.clone();
            move || {
                let mut watcher = Watcher::default();
                let mut last_ok = Instant::now();
                let mut warned = false;
                let mut last_dump: Option<Instant> = None;
                while !stop.load(Ordering::Relaxed) {
                    let mut events = Vec::new();
                    if let Some(tree) = platform.ui_tree(args.pid) {
                        last_ok = Instant::now();
                        if last_dump.is_none_or(|t| t.elapsed() > WARN_AFTER) {
                            last_dump = Some(Instant::now());
                            crate::ax::dump_if_requested(&tree, "teams");
                        }
                        events = watcher.on_reading(args.pid, teams::read(&tree));
                    } else if !warned && last_ok.elapsed() >= WARN_AFTER {
                        warned = true;
                        events.push(Event::PermissionsChanged(PermissionsChangedEvent {
                            kind: PermissionName::Accessibility,
                            status: PermissionStatusName::Denied,
                        }));
                    }
                    for e in events {
                        if out.send(wire_event(&e)).is_err() {
                            return;
                        }
                    }
                    std::thread::sleep(EVERY);
                }
            }
        })?;
        self.running = Some((stop, worker));
        Ok(())
    }

    pub fn unwatch(&mut self) {
        if let Some((stop, worker)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::teams::tests::meeting;

    #[test]
    fn only_changes_are_emitted() {
        let mut w = Watcher::default();
        let first = w.on_reading(7, teams::read(&[meeting()]));
        assert!(matches!(&first[..], [Event::SpeakersRoster(r), Event::SpeakersActive(a)]
            if r.participants.len() == 3 && a.names == ["Luis Pérez"]));
        assert!(w.on_reading(7, teams::read(&[meeting()])).is_empty());
        assert!(w.on_reading(7, teams::TeamsReading::default()).is_empty(), "sin reunión no se borra nada");
        let mut quiet = teams::read(&[meeting()]);
        quiet.active.clear();
        assert!(matches!(&w.on_reading(7, quiet)[..], [Event::SpeakersActive(a)] if a.names.is_empty()));
    }
}
