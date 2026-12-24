//! Captura de audio. Cada pista es un hilo que lee uno o varios flujos del
//! servidor, los mezcla al ritmo del reloj y emite PCM mono a 16 kHz.
//!
//! - Micrófono: el elegido o el predeterminado.
//! - Sistema: lo que suena en la salida predeterminada, o SOLO las apps pedidas,
//!   leyendo del monitor de su salida el flujo de cada una.
//!
//! Una vez por segundo se mira qué ha cambiado (dispositivos, apps que empiezan
//! a sonar) y se abren o cierran flujos sin cortar la pista.

use crate::processes;
use crate::pulse::{Query, text};
use acta_sidecar_kit::assemble::OUTPUT_SAMPLE_RATE;
use acta_sidecar_kit::mixer::Mixer;
use acta_sidecar_kit::protocol::{CaptureStartArgs, ErrorCode, Outgoing, TrackName};
use acta_sidecar_kit::session::{LaunchError, SpawnedTracks, TrackControls, TrackLauncher};
use acta_sidecar_kit::track::{TrackIo, stop_tracks, track_label};
use acta_sidecar_kit::{lock, matching};
use anyhow::{Context, Result};
use futures::executor::block_on;
use pulseaudio::Client;
use pulseaudio::RecordStream;
use pulseaudio::protocol::{RecordStreamParams, SampleFormat, SampleSpec, ChannelMap, stream::{BufferAttr, StreamFlags}};
use std::collections::BTreeMap;
use std::ffi::CString;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const TICK: Duration = Duration::from_millis(20);
const CHECK: Duration = Duration::from_secs(1);
/// Un micrófono siempre entrega audio. Si calla del todo, se reabre.
const MIC_SILENT: Duration = Duration::from_secs(4);
/// Cuánto se espera a que vuelva el servidor de audio.
const RECONNECT_LIMIT: Duration = Duration::from_secs(20);

/// Qué se graba en la pista del sistema. Vacío = toda la salida.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Target {
    pids: Vec<i32>,
    bundle_ids: Vec<String>,
}

impl Target {
    fn is_everything(&self) -> bool {
        self.pids.is_empty() && self.bundle_ids.is_empty()
    }

    fn wants(&self, roots: &[u32], processes: &processes::Processes, pid: Option<u32>, aliases: &[String]) -> bool {
        let root = pid.map(|p| processes.root(p));
        let mut names = aliases.to_vec();
        names.extend(root.and_then(|r| processes.exe(r)).map(str::to_owned));
        root.is_some_and(|r| roots.contains(&r)) || self.bundle_ids.iter().any(|b| matching::matches(b, &names))
    }
}

/// Un flujo que hay que tener abierto.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Wanted {
    source: String,
    /// Solo este flujo de reproducción.
    input: Option<u32>,
}

#[derive(Default)]
struct Shared {
    paused: AtomicBool,
    stop: AtomicBool,
    target: Mutex<Target>,
    generation: AtomicU64,
}

/// Micrófono que toca: el elegido si está conectado; si no, el predeterminado.
fn wanted_mic(q: &mut Query, uid: Option<&str>) -> Result<(Wanted, String)> {
    let inputs = q.devices()?.inputs;
    let device = uid
        .and_then(|u| inputs.iter().find(|d| d.uid == u))
        .or_else(|| inputs.iter().find(|d| d.is_default))
        .or(inputs.first())
        .context("no hay ningún micrófono")?;
    Ok((Wanted { source: device.uid.clone(), input: None }, device.name.clone()))
}

fn wanted_system(q: &mut Query, target: &Target) -> Result<(Vec<Wanted>, String)> {
    let monitors: BTreeMap<u32, String> =
        q.sources()?.iter().filter_map(|s| Some((s.monitor_of_sink_index?, text(&s.name)))).collect();
    if target.is_everything() {
        let default = q.server()?.default_sink_name.map(|n| text(&n)).unwrap_or_default();
        let sinks = q.sinks()?;
        let sink = sinks.iter().find(|s| text(&s.name) == default).or(sinks.first()).context("no hay ninguna salida de audio")?;
        let source = monitors.get(&sink.index).context("la salida de audio no se puede grabar")?.clone();
        return Ok((vec![Wanted { source, input: None }], default));
    }
    let processes = processes::snapshot();
    let roots: Vec<u32> = target.pids.iter().map(|p| processes.root(p.cast_unsigned())).collect();
    let mut out: Vec<Wanted> = q
        .playing()?
        .into_iter()
        .filter(|s| target.wants(&roots, &processes, s.pid, &s.aliases))
        .filter_map(|s| Some(Wanted { source: monitors.get(&s.sink)?.clone(), input: Some(s.index) }))
        .collect();
    out.sort();
    Ok((out, String::new()))
}

struct Open {
    id: u32,
    _stream: RecordStream,
}

type Packet = (u32, Vec<i16>);

fn open(client: &Client, wanted: &Wanted, id: u32, tx: &SyncSender<Packet>) -> Result<Open> {
    let params = RecordStreamParams {
        sample_spec: SampleSpec { format: SampleFormat::S16Le, channels: 1, sample_rate: OUTPUT_SAMPLE_RATE },
        channel_map: ChannelMap::mono(),
        source_name: Some(CString::new(wanted.source.as_str())?),
        direct_on_input_index: wanted.input,
        // Trozos de 20 ms: por defecto llegarían de dos en dos segundos.
        buffer_attr: BufferAttr { fragment_size: OUTPUT_SAMPLE_RATE * 2 / 50, ..BufferAttr::default() },
        flags: StreamFlags { adjust_latency: true, ..StreamFlags::default() },
        ..RecordStreamParams::default()
    };
    let tx = tx.clone();
    let sink = move |data: &[u8]| {
        let samples = data.as_chunks::<2>().0.iter().map(|b| i16::from_le_bytes(*b)).collect();
        // Si la pista no da abasto se pierde el trozo y el reloj lo tapa.
        let _ = tx.try_send((id, samples));
    };
    let stream = block_on(client.create_record_stream(params, sink)).with_context(|| format!("grabar de {}", wanted.source))?;
    Ok(Open { id, _stream: stream })
}

struct Track<'a> {
    kind: TrackName,
    mic_uid: Option<String>,
    io: &'a TrackIo,
    shared: &'a Shared,
    client: Option<(Client, Query)>,
    streams: BTreeMap<Wanted, Open>,
    next_id: u32,
    tx: SyncSender<Packet>,
    device: Option<String>,
}

impl Track<'_> {
    /// Abre y cierra flujos hasta tener los que tocan.
    fn sync(&mut self, mixer: &mut Mixer) -> Result<()> {
        if self.client.is_none() {
            let client = Client::from_env(c"acta").context("conectar con el servidor de audio")?;
            self.client = Some((client, Query::connect()?));
        }
        let Some((client, query)) = self.client.as_mut() else { return Ok(()) };
        let (wanted, device) = match self.kind {
            TrackName::Mic => {
                let (w, name) = wanted_mic(query, self.mic_uid.as_deref())?;
                (vec![w], name)
            }
            TrackName::System => wanted_system(query, &lock(&self.shared.target).clone())?,
        };
        self.streams.retain(|w, open| {
            let keep = wanted.contains(w);
            if !keep {
                mixer.remove(open.id);
            }
            keep
        });
        for w in &wanted {
            if !self.streams.contains_key(w) {
                self.next_id += 1;
                match open(client, w, self.next_id, &self.tx) {
                    Ok(o) => {
                        self.streams.insert(w.clone(), o);
                    }
                    // Una app que justo dejó de sonar no es un fallo de la pista.
                    Err(e) if w.input.is_some() => eprintln!("acta-linux: {e:#}"),
                    Err(e) => return Err(e),
                }
            }
        }
        if !device.is_empty() && self.device.as_ref() != Some(&device) {
            if self.device.is_some() {
                self.io.device_changed(wanted.first().map(|w| w.source.clone()), Some(device.clone()), "default_changed");
            }
            self.device = Some(device);
        }
        Ok(())
    }

    fn reset(&mut self, mixer: &mut Mixer) {
        self.streams.values().for_each(|o| mixer.remove(o.id));
        self.streams.clear();
        self.client = None;
    }

    fn run(&mut self, rx: &Receiver<Packet>) -> Result<()> {
        let mut mixer = Mixer::new(Instant::now());
        self.sync(&mut mixer)?;
        let mut generation = self.shared.generation.load(Ordering::Acquire);
        let (mut next_check, mut last_audio) = (Instant::now() + CHECK, Instant::now());
        let mut lost: Option<Instant> = None;
        let mut was_paused = false;
        loop {
            let stopping = self.shared.stop.load(Ordering::Relaxed);
            thread::sleep(TICK);
            let now = Instant::now();
            let paused = self.shared.paused.load(Ordering::Relaxed);
            for (id, samples) in rx.try_iter() {
                last_audio = now;
                if !paused && self.streams.values().any(|o| o.id == id) {
                    mixer.push(id, &samples);
                }
            }
            if paused != was_paused {
                if paused {
                    self.io.discard();
                } else {
                    mixer.restart(now);
                }
                was_paused = paused;
            }
            if !paused {
                let samples = mixer.pull(now);
                if !samples.is_empty() && !self.io.push(&samples) {
                    return Ok(());
                }
            }
            if stopping {
                return Ok(());
            }
            let current = self.shared.generation.load(Ordering::Acquire);
            if now < next_check && current == generation {
                continue;
            }
            generation = current;
            next_check = now + CHECK;
            if self.kind == TrackName::Mic && now - last_audio > MIC_SILENT {
                eprintln!("acta-linux: el micrófono no entrega audio; se vuelve a abrir");
                last_audio = now;
                self.reset(&mut mixer);
            }
            match self.sync(&mut mixer) {
                Ok(()) => lost = None,
                Err(e) => {
                    if lost.get_or_insert(now).elapsed() > RECONNECT_LIMIT {
                        return Err(e);
                    }
                    eprintln!("acta-linux: pista {}: {e:#}; se reintenta", track_label(self.kind));
                    self.reset(&mut mixer);
                }
            }
        }
    }
}

fn track_main(kind: TrackName, mic_uid: Option<String>, io: &TrackIo, shared: &Shared) {
    let (tx, rx) = sync_channel(500);
    let mut track = Track { kind, mic_uid, io, shared, client: None, streams: BTreeMap::new(), next_id: 0, tx, device: None };
    if let Err(e) = track.run(&rx) {
        io.fail(format!("{e:#}"));
    }
}

/// PID que cubre un objetivo ahora mismo.
fn covered(target: &Target) -> Vec<i32> {
    let mut pids = target.pids.clone();
    if !target.bundle_ids.is_empty() {
        for app in crate::pulse::audio_processes().unwrap_or_default() {
            let mut names = app.aliases;
            names.push(app.app.bundle_id);
            if target.bundle_ids.iter().any(|b| matching::matches(b, &names)) {
                pids.extend(app.app.audio_pids);
            }
        }
    }
    pids.sort_unstable();
    pids.dedup();
    pids
}

pub struct LinuxLauncher;

impl TrackLauncher for LinuxLauncher {
    fn os_version(&self) -> String {
        std::fs::read_to_string("/etc/os-release")
            .ok()
            .and_then(|t| t.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_owned())))
            .unwrap_or_else(|| "Linux".into())
    }

    fn launch(&mut self, args: &CaptureStartArgs, out: &SyncSender<Outgoing>) -> Result<SpawnedTracks, LaunchError> {
        let internal = |e: anyhow::Error| LaunchError { code: ErrorCode::Internal, message: format!("{e:#}") };
        let uid = args.mic.device_uid.clone().filter(|u| !u.is_empty());
        let mut mic_device = None;
        if args.mic.enabled {
            let mut query = Query::connect().map_err(internal)?;
            let inputs = query.devices().map_err(internal)?.inputs;
            if let Some(uid) = &uid
                && !inputs.iter().any(|d| d.uid == *uid)
            {
                return Err(LaunchError { code: ErrorCode::NotFound, message: format!("no input device with uid {uid}") });
            }
            mic_device = inputs.iter().find(|d| uid.as_ref().map_or(d.is_default, |u| d.uid == *u)).map(|d| d.name.clone());
        }
        let target = Target { pids: args.system.pids.clone(), bundle_ids: args.system.bundle_ids.clone() };
        let system_pids = if args.system.enabled { covered(&target) } else { vec![] };
        let shared = Arc::new(Shared { target: Mutex::new(target), ..Shared::default() });
        let mut controls = Box::new(Controls { shared, has_system: args.system.enabled, tracks: Vec::new() });
        for (enabled, kind) in [(args.mic.enabled, TrackName::Mic), (args.system.enabled, TrackName::System)] {
            if !enabled {
                continue;
            }
            let io = TrackIo::new(out.clone(), kind, args.frame_ms);
            let worker = thread::Builder::new().name(format!("acta-{}", track_label(kind))).spawn({
                let (io, shared, uid) = (io.clone(), controls.shared.clone(), uid.clone());
                move || track_main(kind, uid, &io, &shared)
            });
            match worker {
                Ok(worker) => controls.tracks.push((worker, io)),
                Err(e) => io.fail(format!("no se pudo crear el hilo de captura: {e}")),
            }
        }
        Ok(SpawnedTracks { mic_device, system_pids, controls })
    }
}

struct Controls {
    shared: Arc<Shared>,
    has_system: bool,
    tracks: Vec<(thread::JoinHandle<()>, Arc<TrackIo>)>,
}

impl TrackControls for Controls {
    fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    fn retarget(&self, pids: &[i32], bundle_ids: &[String]) -> Result<Vec<i32>, LaunchError> {
        if !self.has_system {
            return Err(LaunchError { code: ErrorCode::NotFound, message: "system track not running".into() });
        }
        let target = Target { pids: pids.to_vec(), bundle_ids: bundle_ids.to_vec() };
        let covered = covered(&target);
        *lock(&self.shared.target) = target;
        self.shared.generation.fetch_add(1, Ordering::Release);
        Ok(covered)
    }

    fn stop_and_join(self: Box<Self>) {
        self.shared.stop.store(true, Ordering::Relaxed);
        stop_tracks(self.tracks, Instant::now() + Duration::from_secs(7));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn a_target_takes_the_helpers_of_its_app_and_nothing_else() {
        let p = |pid, parent, exe: &str| (pid, (parent, exe.to_owned()));
        let tree = processes::Processes(HashMap::from([p(20, 1, "chrome"), p(21, 20, "chrome"), p(30, 1, "spotify")]));
        let by_pid = Target { pids: vec![21], bundle_ids: vec![] };
        assert!(by_pid.wants(&[20], &tree, Some(21), &[]));
        assert!(!by_pid.wants(&[20], &tree, Some(30), &[]));
        let by_id = Target { pids: vec![], bundle_ids: vec!["google-chrome".into()] };
        assert!(by_id.wants(&[], &tree, Some(21), &[]));
        assert!(!by_id.wants(&[], &tree, Some(30), &["spotify".into()]));
        assert!(by_id.wants(&[], &tree, None, &["chrome".into()]), "sin PID vale el nombre");
        assert!(Target::default().is_everything());
    }

    #[test]
    fn retarget_needs_a_system_track() {
        let shared = Arc::new(Shared::default());
        let c = Controls { shared: shared.clone(), has_system: false, tracks: vec![] };
        assert_eq!(c.retarget(&[1], &[]).unwrap_err().code, ErrorCode::NotFound);
        let c = Controls { shared: shared.clone(), has_system: true, tracks: vec![] };
        assert_eq!(c.retarget(&[7], &[]).unwrap(), [7]);
        assert_eq!(lock(&shared.target).pids, [7]);
        assert_eq!(shared.generation.load(Ordering::Relaxed), 1);
    }
}
