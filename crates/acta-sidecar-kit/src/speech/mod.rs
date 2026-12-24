//! `asr.*`, `diarize.run`, `voiceprint.embed` y `models.*`: todo en local.
//!
//! La lógica (tramos, progreso, cancelación, ficheros de salida) no sabe qué
//! modelo hay debajo: entra por [`SpeechEngine`]. El motor real es
//! `sherpa` y solo se compila con la feature `speech`.

#[cfg(feature = "speech")]
mod download;
pub mod live;
pub mod mapping;
pub mod models;
pub mod plan;
#[cfg(feature = "speech")]
pub mod sherpa;
pub mod wav;

use crate::platform::{PlatformResult, err};
use crate::protocol::{Outgoing, TrackName, wire_event};
use crate::wire::{
    AsrFile, AsrLiveStartArgs, AsrSegmentWire, AsrTranscribeArgs, AsrTranscribeResult, DiarizeRunArgs, DiarizeRunResult, ErrorCode,
    Event, JobProgressEvent, ModelsProgressEvent, ModelsStatusResult, ProtocolError, VoiceprintEmbedArgs, VoiceprintEmbedResult,
};
use crate::{image_ops, lock, track};
use mapping::{Token, Turn};
use plan::Span;
use std::cell::Cell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{SyncSender, sync_channel};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

pub const RATE: usize = 16_000;
const ASR_MODEL: &str = "parakeet-tdt-0.6b-v3";
/// Las huellas solo se comparan con las del mismo modelo: las de macOS
/// (`fluidaudio-…`) y estas nunca se mezclan.
pub const EMBEDDING_MODEL: &str = "sherpa-wespeaker-voxceleb-resnet34-lm-256";
/// Audio de cada voz que se usa para su huella.
const EMBED_MAX: usize = 60 * RATE;
const BLOCK: usize = 30 * RATE;

pub type SpeechResult<T> = Result<T, String>;

/// Lo que ha entendido el modelo en un tramo (tiempos desde su inicio).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Heard {
    pub text: String,
    pub tokens: Vec<Token>,
}

pub trait LiveVad: Send {
    /// ¿Hay alguien hablando tras este audio?
    fn accept(&mut self, samples: &[f32]) -> bool;
}

pub trait SpeechEngine: Send + Sync {
    fn models_root(&self) -> PathBuf;
    /// Deja listo un modelo, descargándolo si falta.
    fn ensure(&self, role: &str, progress: &dyn Fn(f32)) -> SpeechResult<()>;
    /// Tramos con voz del audio que va entregando `next` por bloques.
    fn speech(&self, next: &mut dyn FnMut() -> SpeechResult<Option<Vec<f32>>>) -> SpeechResult<Vec<Span>>;
    fn live_vad(&self) -> SpeechResult<Box<dyn LiveVad>>;
    fn transcribe(&self, samples: &[f32]) -> SpeechResult<Heard>;
    fn diarize(&self, samples: &[f32], speakers: Option<u8>, progress: &mut dyn FnMut(f32)) -> SpeechResult<Vec<Turn>>;
    fn embed(&self, samples: &[f32]) -> SpeechResult<Vec<f32>>;
}

/// El motor de este binario: sherpa-onnx, o uno que dice que falta si se
/// compiló sin la feature `speech`.
#[cfg(feature = "speech")]
pub fn default_engine() -> Arc<dyn SpeechEngine> {
    Arc::new(sherpa::SherpaEngine::new(models::default_root()))
}

#[cfg(not(feature = "speech"))]
pub fn default_engine() -> Arc<dyn SpeechEngine> {
    Arc::new(NoEngine)
}

#[cfg(not(feature = "speech"))]
struct NoEngine;

#[cfg(not(feature = "speech"))]
const NO_ENGINE: &str = "este sidecar se compiló sin motor de voz";

#[cfg(not(feature = "speech"))]
impl SpeechEngine for NoEngine {
    fn models_root(&self) -> PathBuf {
        models::default_root()
    }
    fn ensure(&self, _role: &str, _progress: &dyn Fn(f32)) -> SpeechResult<()> {
        Err(NO_ENGINE.into())
    }
    fn speech(&self, _next: &mut dyn FnMut() -> SpeechResult<Option<Vec<f32>>>) -> SpeechResult<Vec<Span>> {
        Err(NO_ENGINE.into())
    }
    fn live_vad(&self) -> SpeechResult<Box<dyn LiveVad>> {
        Err(NO_ENGINE.into())
    }
    fn transcribe(&self, _samples: &[f32]) -> SpeechResult<Heard> {
        Err(NO_ENGINE.into())
    }
    fn diarize(&self, _samples: &[f32], _speakers: Option<u8>, _progress: &mut dyn FnMut(f32)) -> SpeechResult<Vec<Turn>> {
        Err(NO_ENGINE.into())
    }
    fn embed(&self, _samples: &[f32]) -> SpeechResult<Vec<f32>> {
        Err(NO_ENGINE.into())
    }
}

struct LiveSession {
    worker: JoinHandle<()>,
}

pub struct SpeechService {
    engine: Arc<dyn SpeechEngine>,
    jobs: Mutex<HashMap<String, Arc<AtomicBool>>>,
    live: Mutex<Option<LiveSession>>,
}

fn internal(e: impl ToString) -> ProtocolError {
    err(ErrorCode::Internal, e.to_string())
}

fn write_json<T: serde::Serialize>(path: &str, value: &T) -> PlatformResult<()> {
    let bytes = serde_json::to_vec(value).map_err(internal)?;
    image_ops::write_atomic(Path::new(path), &bytes).map_err(internal)
}

fn open_wav(path: &str) -> PlatformResult<wav::Wav> {
    if !Path::new(path).is_file() {
        return Err(err(ErrorCode::NotFound, format!("wav not found: {path}")));
    }
    wav::Wav::open(Path::new(path)).map_err(internal)
}

/// Un trabajo en marcha: avisa del progreso y se entera de la cancelación.
struct Job<'a> {
    id: &'a str,
    cancelled: Arc<AtomicBool>,
    out: &'a SyncSender<Outgoing>,
    last: Cell<f32>,
}

impl Job<'_> {
    fn check(&self) -> PlatformResult<()> {
        if self.cancelled.load(Ordering::Relaxed) { Err(err(ErrorCode::Cancelled, "job cancelled")) } else { Ok(()) }
    }

    /// Como mucho un aviso por cada 1 %.
    fn progress(&self, fraction: f32, stage: &str) {
        if fraction < 1.0 && fraction - self.last.get() < 0.01 {
            return;
        }
        self.last.set(fraction);
        let event = JobProgressEvent { job_id: self.id.into(), fraction: fraction.clamp(0.0, 1.0), stage: Some(stage.into()) };
        let _ = self.out.send(wire_event(&Event::JobProgress(event)));
    }
}

fn model_progress(out: &SyncSender<Outgoing>, name: &str, fraction: f32, done: bool, error: Option<String>) {
    let _ = out.send(wire_event(&Event::ModelsProgress(ModelsProgressEvent { name: name.into(), fraction, done, error })));
}

impl SpeechService {
    pub fn new(engine: Arc<dyn SpeechEngine>) -> Self {
        Self { engine, jobs: Mutex::default(), live: Mutex::default() }
    }

    fn job<T>(&self, id: &str, out: &SyncSender<Outgoing>, work: impl FnOnce(&Job<'_>) -> PlatformResult<T>) -> PlatformResult<T> {
        let cancelled = Arc::new(AtomicBool::new(false));
        lock(&self.jobs).insert(id.to_owned(), cancelled.clone());
        let job = Job { id, cancelled, out, last: Cell::new(-1.0) };
        job.progress(0.0, "loading");
        let result = work(&job);
        lock(&self.jobs).remove(id);
        result
    }

    /// Descarga si falta, contando el avance como lo hace `models.download`.
    fn ensure(&self, role: &str, out: &SyncSender<Outgoing>) -> PlatformResult<()> {
        let last = Cell::new(-1.0f32);
        let progress = |f: f32| {
            if f - last.get() >= 0.01 {
                last.set(f);
                model_progress(out, role, f.min(0.999), false, None);
            }
        };
        self.engine.ensure(role, &progress).map_err(internal)?;
        if last.get() >= 0.0 {
            model_progress(out, role, 1.0, true, None);
        }
        Ok(())
    }

    pub fn transcribe(&self, a: &AsrTranscribeArgs, out: &SyncSender<Outgoing>) -> PlatformResult<AsrTranscribeResult> {
        if a.model != ASR_MODEL {
            return Err(err(ErrorCode::InvalidArgs, format!("unsupported model {}", a.model)));
        }
        let mut wav = open_wav(&a.wav_path)?;
        self.job(&a.job_id, out, |job| {
            self.ensure("vad", out)?;
            self.ensure("asr", out)?;
            job.check()?;
            let total = wav.len();
            let mut at = 0;
            let regions = self
                .engine
                .speech(&mut || {
                    job.check().map_err(|e| e.message)?;
                    let block = wav.read(Span { start: at, end: at + BLOCK })?;
                    at += block.len();
                    job.progress(0.1 * at as f32 / total.max(1) as f32, "segmenting");
                    Ok((!block.is_empty()).then_some(block))
                })
                .map_err(|e| job.check().err().unwrap_or_else(|| internal(e)))?;
            let spans = plan::padded(&regions, total);
            let mut segments: Vec<AsrSegmentWire> = Vec::new();
            for (i, span) in spans.iter().enumerate() {
                let samples = wav.read(*span).map_err(internal)?;
                for cut in plan::cuts(&samples) {
                    job.check()?;
                    let heard = self.engine.transcribe(&samples[cut.start..cut.end]).map_err(internal)?;
                    segments.extend(on_timeline(heard, Span { start: span.start + cut.start, end: span.start + cut.end }));
                }
                job.progress(0.1 + 0.85 * (i + 1) as f32 / spans.len() as f32, "transcribing");
            }
            let duration_ms = mapping::ms(total as f64 / RATE as f64);
            let count = segments.len() as u32;
            write_json(&a.out_path, &AsrFile { model: a.model.clone(), language: a.language.clone(), duration_ms, segments })?;
            job.progress(1.0, "done");
            Ok(AsrTranscribeResult { out_path: a.out_path.clone(), segments: count, duration_ms })
        })
    }

    pub fn diarize(&self, a: &DiarizeRunArgs, out: &SyncSender<Outgoing>) -> PlatformResult<DiarizeRunResult> {
        let mut wav = open_wav(&a.wav_path)?;
        self.job(&a.job_id, out, |job| {
            self.ensure("diarizer", out)?;
            job.check()?;
            let samples = wav.read(Span { start: 0, end: wav.len() }).map_err(internal)?;
            let mut turns = vec![];
            if samples.len() >= RATE {
                let run = |n: Option<u8>| {
                    self.engine.diarize(&samples, n, &mut |f| job.progress(0.05 + 0.85 * f, "diarizing")).map_err(internal)
                };
                turns = run(a.num_speakers)?;
                let found = mapping::speakers(&turns).len();
                // Fuera de los límites pedidos se repite con el número justo.
                let limit = a
                    .max_speakers
                    .filter(|m| a.num_speakers.is_none() && found > usize::from(*m))
                    .or(a.min_speakers.filter(|m| a.num_speakers.is_none() && found > 0 && found < usize::from(*m)));
                if let Some(n) = limit {
                    turns = run(Some(n))?;
                }
            }
            job.check()?;
            let turns = mapping::exclusive(turns);
            let mut embeddings = Vec::new();
            for (speaker, _) in mapping::speakers(&turns) {
                let voice = voice_of(&samples, &turns, speaker);
                // Una voz que solo dice «sí» puede no dar para una huella.
                match self.engine.embed(&voice) {
                    Ok(e) => embeddings.push((speaker, e)),
                    Err(e) => eprintln!("sidecar: voz {speaker} sin huella: {e}"),
                }
            }
            let file = mapping::diarization_file(EMBEDDING_MODEL, &turns, &embeddings);
            write_json(&a.out_path, &file)?;
            job.progress(1.0, "done");
            Ok(DiarizeRunResult { out_path: a.out_path.clone(), speakers: file.speakers.len() as u32 })
        })
    }

    pub fn embed(&self, a: &VoiceprintEmbedArgs, out: &SyncSender<Outgoing>) -> PlatformResult<VoiceprintEmbedResult> {
        let mut wav = open_wav(&a.wav_path)?;
        let mut samples = Vec::new();
        for s in a.spans.iter().filter(|s| s.end_ms > s.start_ms) {
            let at = |ms: u64| usize::try_from(ms).unwrap_or(usize::MAX).saturating_mul(RATE / 1_000);
            samples.extend(wav.read(Span { start: at(s.start_ms), end: at(s.end_ms) }).map_err(internal)?);
            if samples.len() >= EMBED_MAX {
                break;
            }
        }
        if samples.is_empty() {
            return Err(err(ErrorCode::InvalidArgs, "no valid spans"));
        }
        self.ensure("diarizer", out)?;
        let embedding = mapping::normalized(&self.engine.embed(&samples).map_err(internal)?);
        Ok(VoiceprintEmbedResult { embedding, model: EMBEDDING_MODEL.into() })
    }

    pub fn models_status(&self) -> ModelsStatusResult {
        ModelsStatusResult { models: models::status(&self.engine.models_root()) }
    }

    /// Responde ya; el avance va por `models.progress`.
    pub fn download(self: &Arc<Self>, name: &str, out: SyncSender<Outgoing>) -> PlatformResult<()> {
        if models::files(name).is_none() {
            return Err(err(ErrorCode::InvalidArgs, format!("unknown model {name}")));
        }
        let (service, name) = (self.clone(), name.to_owned());
        std::thread::Builder::new()
            .name("download".into())
            .spawn(move || {
                let last = Cell::new(-1.0f32);
                let result = service.engine.ensure(&name, &|f| {
                    if f - last.get() >= 0.01 {
                        last.set(f);
                        model_progress(&out, &name, f.min(0.999), false, None);
                    }
                });
                match result {
                    Ok(()) => model_progress(&out, &name, 1.0, true, None),
                    Err(e) => model_progress(&out, &name, 0.0, false, Some(e)),
                }
            })
            .map(|_| ())
            .map_err(internal)
    }

    pub fn cancel(&self, job_id: &str) -> PlatformResult<()> {
        match lock(&self.jobs).get(job_id) {
            Some(flag) => {
                flag.store(true, Ordering::Relaxed);
                Ok(())
            }
            None => Err(err(ErrorCode::NotFound, format!("no job {job_id}"))),
        }
    }

    pub fn cancel_all(&self) {
        lock(&self.jobs).values().for_each(|f| f.store(true, Ordering::Relaxed));
    }

    pub fn live_start(&self, a: AsrLiveStartArgs, out: SyncSender<Outgoing>) -> PlatformResult<()> {
        self.live_stop();
        self.ensure("vad", &out)?;
        self.ensure("asr", &out)?;
        // Carga el modelo ya, para que la primera frase no espere.
        self.engine.transcribe(&vec![0.0; RATE]).map_err(internal)?;
        let mut tracks: Vec<live::Utterance> = Vec::new();
        for (wire, track) in [(crate::wire::TrackName::Mic, TrackName::Mic), (crate::wire::TrackName::System, TrackName::System)] {
            if a.tracks.contains(&wire) {
                tracks.push(live::Utterance::new(track, self.engine.live_vad().map_err(internal)?));
            }
        }
        let (tx, rx) = sync_channel(600);
        let engine = self.engine.clone();
        let worker = std::thread::Builder::new()
            .name("live".into())
            .spawn(move || live::run(&rx, tracks, &*engine, &out))
            .map_err(internal)?;
        *lock(&self.live) = Some(LiveSession { worker });
        track::set_tap(Some(tx));
        Ok(())
    }

    pub fn live_stop(&self) {
        let session = lock(&self.live).take();
        if let Some(session) = session {
            track::set_tap(None);
            let _ = session.worker.join();
        }
    }
}

/// Lo entendido en un tramo, con los tiempos del fichero.
fn on_timeline(heard: Heard, span: Span) -> Vec<AsrSegmentWire> {
    let secs = |s: usize| s as f64 / RATE as f64;
    if heard.tokens.is_empty() {
        let text = heard.text.trim().to_owned();
        let (start_ms, end_ms) = (mapping::ms(secs(span.start)), mapping::ms(secs(span.end)));
        return if text.is_empty() { vec![] } else { vec![AsrSegmentWire { start_ms, end_ms, text, confidence: None, words: vec![] }] };
    }
    let offset = secs(span.start);
    let tokens: Vec<Token> =
        heard.tokens.into_iter().map(|t| Token { start: t.start + offset, end: t.end + offset, ..t }).collect();
    mapping::segments(&tokens)
}

/// El audio de una voz, empezando por sus turnos más largos.
fn voice_of(samples: &[f32], turns: &[Turn], speaker: i32) -> Vec<f32> {
    let mut mine: Vec<&Turn> = turns.iter().filter(|t| t.speaker == speaker).collect();
    mine.sort_by(|a, b| (b.end - b.start).total_cmp(&(a.end - a.start)));
    let mut out = Vec::new();
    for t in mine {
        let (from, to) = ((t.start * RATE as f64) as usize, (t.end * RATE as f64) as usize);
        out.extend_from_slice(samples.get(from.min(samples.len())..to.min(samples.len())).unwrap_or_default());
        if out.len() >= EMBED_MAX {
            break;
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;
    use crate::wire::{DiarizationFile, SpanMs};
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    /// Motor de mentira: voz = fuerte, silencio = cero; «hola» por tramo.
    #[derive(Default)]
    pub(crate) struct FakeEngine {
        pub cancel_during: Mutex<Option<Arc<SpeechService>>>,
        pub voices: i32,
    }

    pub(crate) struct LoudVad;
    impl LiveVad for LoudVad {
        fn accept(&mut self, samples: &[f32]) -> bool {
            samples.iter().any(|s| s.abs() > 0.1)
        }
    }

    impl SpeechEngine for FakeEngine {
        fn models_root(&self) -> PathBuf {
            PathBuf::from("/no/existe")
        }
        fn ensure(&self, role: &str, progress: &dyn Fn(f32)) -> SpeechResult<()> {
            if role == "diarizer" {
                progress(0.5);
            }
            Ok(())
        }
        fn speech(&self, next: &mut dyn FnMut() -> SpeechResult<Option<Vec<f32>>>) -> SpeechResult<Vec<Span>> {
            let mut all = Vec::new();
            while let Some(b) = next()? {
                all.extend(b);
            }
            let mut out: Vec<Span> = Vec::new();
            for (i, _) in all.iter().enumerate().filter(|(_, s)| s.abs() > 0.1) {
                match out.last_mut() {
                    Some(l) if i - l.end < RATE / 4 => l.end = i + 1,
                    _ => out.push(Span { start: i, end: i + 1 }),
                }
            }
            Ok(out)
        }
        fn live_vad(&self) -> SpeechResult<Box<dyn LiveVad>> {
            Ok(Box::new(LoudVad))
        }
        fn transcribe(&self, samples: &[f32]) -> SpeechResult<Heard> {
            if let Some(s) = lock(&self.cancel_during).as_ref() {
                s.cancel_all();
            }
            let end = samples.len() as f64 / RATE as f64;
            let token = Token { text: " Hola.".into(), start: 0.5_f64.min(end), end };
            Ok(Heard { text: format!("Hola {}", samples.len() / RATE), tokens: vec![token] })
        }
        fn diarize(&self, samples: &[f32], n: Option<u8>, progress: &mut dyn FnMut(f32)) -> SpeechResult<Vec<Turn>> {
            progress(1.0);
            let n = n.map_or(self.voices, i32::from);
            let each = samples.len() as f64 / RATE as f64 / f64::from(n.max(1));
            Ok((0..n).map(|s| Turn { speaker: s, start: f64::from(s) * each, end: f64::from(s + 1) * each }).collect())
        }
        fn embed(&self, _samples: &[f32]) -> SpeechResult<Vec<f32>> {
            Ok(vec![0.0, 2.0])
        }
    }

    struct Harness {
        dir: tempfile::TempDir,
        engine: Arc<FakeEngine>,
        service: Arc<SpeechService>,
        out: SyncSender<Outgoing>,
        rx: Receiver<Outgoing>,
    }

    fn harness(voices: i32) -> Harness {
        let engine = Arc::new(FakeEngine { voices, ..FakeEngine::default() });
        let (out, rx) = sync_channel(1_000);
        let dir = tempfile::tempdir().unwrap();
        // 2 s de silencio, 3 s de voz, 2 s de silencio, 1 s de voz.
        let samples: Vec<i16> =
            [(0, 2), (16_000, 3), (0, 2), (16_000, 1)].iter().flat_map(|(v, s)| vec![*v; s * RATE]).collect();
        wav::tests::write(&dir.path().join("a.wav"), 16_000, 1, &samples);
        Harness { service: Arc::new(SpeechService::new(engine.clone())), engine, dir, out, rx }
    }

    impl Harness {
        fn path(&self, name: &str) -> String {
            self.dir.path().join(name).to_string_lossy().into_owned()
        }
        fn asr(&self) -> AsrTranscribeArgs {
            AsrTranscribeArgs {
                job_id: "j".into(),
                wav_path: self.path("a.wav"),
                out_path: self.path("t/asr.json"),
                language: Some("es".into()),
                model: ASR_MODEL.into(),
            }
        }
        fn diarize(&self, max: Option<u8>) -> DiarizationFile {
            let a = DiarizeRunArgs {
                job_id: "d".into(),
                wav_path: self.path("a.wav"),
                out_path: self.path("d.json"),
                num_speakers: None,
                min_speakers: None,
                max_speakers: max,
            };
            self.service.diarize(&a, &self.out).unwrap();
            serde_json::from_slice(&std::fs::read(self.path("d.json")).unwrap()).unwrap()
        }
    }

    #[test]
    fn transcription_keeps_the_times_of_the_file() {
        let h = harness(1);
        let r = h.service.transcribe(&h.asr(), &h.out).unwrap();
        assert_eq!((r.segments, r.duration_ms), (2, 8_000));
        let f: AsrFile = serde_json::from_slice(&std::fs::read(&r.out_path).unwrap()).unwrap();
        // El tramo empieza 0,5 s antes de la voz y el texto 0,5 s después.
        assert_eq!(f.segments.iter().map(|s| s.start_ms).collect::<Vec<_>>(), [2_000, 7_000]);
        assert_eq!(f.segments[0].text, "Hola.");
        let progress = h.rx.try_iter().filter(|o| o.to_line().unwrap().contains("job.progress")).count();
        assert!(progress >= 3);
    }

    #[test]
    fn a_cancelled_job_stops_and_writes_nothing() {
        let h = harness(1);
        *lock(&h.engine.cancel_during) = Some(h.service.clone());
        assert_eq!(h.service.transcribe(&h.asr(), &h.out).unwrap_err().code, ErrorCode::Cancelled);
        assert!(!Path::new(&h.asr().out_path).exists());
        assert_eq!(h.service.cancel("j").unwrap_err().code, ErrorCode::NotFound, "ya no está");
    }

    #[test]
    fn missing_audio_and_unknown_models_are_said() {
        let h = harness(1);
        let missing = AsrTranscribeArgs { wav_path: h.path("no.wav"), ..h.asr() };
        assert_eq!(h.service.transcribe(&missing, &h.out).unwrap_err().code, ErrorCode::NotFound);
        let model = AsrTranscribeArgs { model: "otro".into(), ..h.asr() };
        assert_eq!(h.service.transcribe(&model, &h.out).unwrap_err().code, ErrorCode::InvalidArgs);
        assert_eq!(h.service.download("otro", h.out.clone()).unwrap_err().code, ErrorCode::InvalidArgs);
    }

    #[test]
    fn voices_get_a_print_and_respect_the_limit() {
        let h = harness(4);
        let f = h.diarize(None);
        assert_eq!(f.speakers.len(), 4);
        assert_eq!(f.embedding_model, EMBEDDING_MODEL);
        assert_eq!(f.speakers[0].embedding, [0.0, 1.0]);
        assert_eq!(h.diarize(Some(2)).speakers.len(), 2);
        assert!(h.rx.try_iter().any(|o| o.to_line().unwrap().contains(r#""name":"diarizer""#)), "avisa de la descarga");
        assert!(harness(0).diarize(None).speakers.is_empty(), "sin voz no es un fallo");
    }

    #[test]
    fn a_voiceprint_needs_some_audio() {
        let h = harness(1);
        let args = |start_ms, end_ms| VoiceprintEmbedArgs { wav_path: h.path("a.wav"), spans: vec![SpanMs { start_ms, end_ms }] };
        assert_eq!(h.service.embed(&args(2_000, 4_000), &h.out).unwrap().embedding, [0.0, 1.0]);
        assert_eq!(h.service.embed(&args(90_000, 95_000), &h.out).unwrap_err().code, ErrorCode::InvalidArgs);
    }

    #[test]
    fn live_listens_to_the_recording_until_it_is_stopped() {
        let h = harness(1);
        let args = AsrLiveStartArgs { tracks: vec![crate::wire::TrackName::Mic], language: None };
        h.service.live_start(args, h.out.clone()).unwrap();
        let (io_tx, _io_rx) = sync_channel(100);
        let io = track::TrackIo::new(io_tx, TrackName::Mic, 100);
        io.push(&vec![16_000; RATE]);
        std::thread::sleep(Duration::from_millis(50));
        io.push(&vec![0; RATE]);
        let line = h.rx.recv_timeout(Duration::from_secs(5)).unwrap().to_line().unwrap();
        assert!(line.contains("asr.partial") && line.contains(r#""is_final":true"#), "{line}");
        h.service.live_stop();
        io.push(&vec![16_000; RATE]);
        assert!(h.rx.try_recv().is_err());
    }
}
