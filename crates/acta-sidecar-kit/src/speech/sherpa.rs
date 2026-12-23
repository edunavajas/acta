//! Motor real con sherpa-onnx (onnxruntime enlazado dentro del sidecar).

use super::mapping::{Token, Turn};
use super::plan::Span;
use super::{Heard, LiveVad, RATE, SpeechEngine, SpeechResult, download, models};
use crate::lock;
use sherpa_onnx::{
    FastClusteringConfig, OfflineRecognizer, OfflineRecognizerConfig, OfflineSpeakerDiarization, OfflineSpeakerDiarizationConfig,
    OfflineTransducerModelConfig, SileroVadModelConfig, SpeakerEmbeddingExtractor, SpeakerEmbeddingExtractorConfig,
    VadModelConfig, VoiceActivityDetector,
};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Distancia a partir de la que dos trozos son voces distintas.
const CLUSTER_THRESHOLD: f32 = 0.7;
const VAD_WINDOW: usize = 512;

pub struct SherpaEngine {
    root: PathBuf,
    recognizer: Mutex<Option<Arc<OfflineRecognizer>>>,
    extractor: Mutex<Option<Arc<SpeakerEmbeddingExtractor>>>,
    /// Una descarga por rol a la vez: la segunda espera y encuentra el fichero.
    download: Mutex<()>,
}

/// Deja un núcleo libre para la reunión, sin pasar de ocho.
fn threads() -> i32 {
    std::thread::available_parallelism().map_or(2, |n| (n.get() as i32 - 1).clamp(1, 8))
}

impl SherpaEngine {
    pub fn new(root: PathBuf) -> Self {
        Self { root, recognizer: Mutex::default(), extractor: Mutex::default(), download: Mutex::default() }
    }

    fn file(&self, role: &str, name: &str) -> Option<String> {
        Some(models::path(&self.root, role, name).to_string_lossy().into_owned())
    }

    fn recognizer(&self) -> SpeechResult<Arc<OfflineRecognizer>> {
        let mut slot = lock(&self.recognizer);
        if let Some(r) = slot.as_ref() {
            return Ok(r.clone());
        }
        let mut config = OfflineRecognizerConfig::default();
        config.model_config.transducer = OfflineTransducerModelConfig {
            encoder: self.file("asr", "encoder.int8.onnx"),
            decoder: self.file("asr", "decoder.int8.onnx"),
            joiner: self.file("asr", "joiner.int8.onnx"),
        };
        config.model_config.tokens = self.file("asr", "tokens.txt");
        config.model_config.model_type = Some("nemo_transducer".into());
        config.model_config.num_threads = threads();
        let r = Arc::new(OfflineRecognizer::create(&config).ok_or("no se pudo cargar el modelo de transcripción")?);
        *slot = Some(r.clone());
        Ok(r)
    }

    fn extractor_config(&self) -> SpeakerEmbeddingExtractorConfig {
        SpeakerEmbeddingExtractorConfig {
            model: self.file("diarizer", "embedding.onnx"),
            num_threads: threads(),
            ..SpeakerEmbeddingExtractorConfig::default()
        }
    }

    fn detector(&self, min_silence: f32) -> SpeechResult<VoiceActivityDetector> {
        let config = VadModelConfig {
            silero_vad: SileroVadModelConfig {
                model: self.file("vad", "silero_vad_v5.onnx"),
                threshold: 0.5,
                min_silence_duration: min_silence,
                min_speech_duration: 0.2,
                window_size: VAD_WINDOW as i32,
                // Sin tope aquí: los tramos largos los corta `plan::cuts`.
                max_speech_duration: 600.0,
            },
            sample_rate: RATE as i32,
            num_threads: 1,
            ..VadModelConfig::default()
        };
        VoiceActivityDetector::create(&config, 660.0).ok_or_else(|| "no se pudo cargar el detector de voz".into())
    }
}

impl SpeechEngine for SherpaEngine {
    fn models_root(&self) -> PathBuf {
        self.root.clone()
    }

    fn ensure(&self, role: &str, progress: &dyn Fn(f32)) -> SpeechResult<()> {
        let _one = lock(&self.download);
        download::ensure(&self.root, role, progress)
    }

    fn speech(&self, next: &mut dyn FnMut() -> SpeechResult<Option<Vec<f32>>>) -> SpeechResult<Vec<Span>> {
        let vad = self.detector(0.5)?;
        let mut out = Vec::new();
        let mut drain = |vad: &VoiceActivityDetector| {
            while let Some(s) = vad.front() {
                let start = usize::try_from(s.start()).unwrap_or(0);
                out.push(Span { start, end: start + s.samples().len() });
                vad.pop();
            }
        };
        let mut pending: Vec<f32> = Vec::new();
        while let Some(block) = next()? {
            pending.extend(block);
            let whole = pending.len() / VAD_WINDOW * VAD_WINDOW;
            for w in pending[..whole].as_chunks::<VAD_WINDOW>().0 {
                vad.accept_waveform(w);
                drain(&vad);
            }
            pending.drain(..whole);
        }
        vad.flush();
        drain(&vad);
        Ok(out)
    }

    fn live_vad(&self) -> SpeechResult<Box<dyn LiveVad>> {
        Ok(Box::new(Live { vad: self.detector(0.6)?, pending: Vec::new() }))
    }

    fn transcribe(&self, samples: &[f32]) -> SpeechResult<Heard> {
        let r = self.recognizer()?;
        let stream = r.create_stream();
        stream.accept_waveform(RATE as i32, samples);
        r.decode(&stream);
        let result = stream.get_result().ok_or("el modelo no devolvió resultado")?;
        let starts = result.timestamps.unwrap_or_default();
        let durations = result.durations.unwrap_or_default();
        let end = samples.len() as f64 / RATE as f64;
        let tokens = if starts.len() == result.tokens.len() {
            result
                .tokens
                .into_iter()
                .enumerate()
                .map(|(i, text)| {
                    let start = f64::from(starts[i]);
                    let next = starts.get(i + 1).map_or(end, |s| f64::from(*s));
                    let long = durations.get(i).map_or(0.08, |d| f64::from(*d).max(0.04));
                    Token { text, start, end: (start + long).min(next.max(start)).min(end.max(start)) }
                })
                .collect()
        } else {
            vec![]
        };
        Ok(Heard { text: result.text.trim().to_owned(), tokens })
    }

    fn diarize(&self, samples: &[f32], speakers: Option<u8>, progress: &mut dyn FnMut(f32)) -> SpeechResult<Vec<Turn>> {
        let mut config = OfflineSpeakerDiarizationConfig {
            embedding: self.extractor_config(),
            clustering: FastClusteringConfig {
                num_clusters: speakers.map_or(-1, i32::from),
                threshold: CLUSTER_THRESHOLD,
                ..FastClusteringConfig::default()
            },
            ..OfflineSpeakerDiarizationConfig::default()
        };
        config.segmentation.pyannote.model = self.file("diarizer", "segmentation.onnx");
        config.segmentation.num_threads = threads();
        let diarizer = OfflineSpeakerDiarization::create(&config).ok_or("no se pudieron cargar los modelos de voces")?;
        let result = diarizer.process_with_callback(samples, |done, total| progress(done as f32 / total.max(1) as f32));
        // Sin voz en la pista no hay resultado, y no es un fallo.
        Ok(result
            .map(|r| r.sort_by_start_time())
            .unwrap_or_default()
            .into_iter()
            .map(|s| Turn { speaker: s.speaker, start: f64::from(s.start), end: f64::from(s.end) })
            .collect())
    }

    fn embed(&self, samples: &[f32]) -> SpeechResult<Vec<f32>> {
        let extractor = {
            let mut slot = lock(&self.extractor);
            match slot.as_ref() {
                Some(e) => e.clone(),
                None => {
                    let e = SpeakerEmbeddingExtractor::create(&self.extractor_config());
                    let e = Arc::new(e.ok_or("no se pudo cargar el modelo de huellas de voz")?);
                    *slot = Some(e.clone());
                    e
                }
            }
        };
        let stream = extractor.create_stream().ok_or("sin memoria para la huella de voz")?;
        stream.accept_waveform(RATE as i32, samples);
        stream.input_finished();
        extractor.compute(&stream).ok_or_else(|| "audio demasiado corto para una huella de voz".into())
    }
}

struct Live {
    vad: VoiceActivityDetector,
    pending: Vec<f32>,
}

impl LiveVad for Live {
    fn accept(&mut self, samples: &[f32]) -> bool {
        self.pending.extend_from_slice(samples);
        let whole = self.pending.len() / VAD_WINDOW * VAD_WINDOW;
        for w in self.pending[..whole].as_chunks::<VAD_WINDOW>().0 {
            self.vad.accept_waveform(w);
            self.vad.clear();
        }
        self.pending.drain(..whole);
        self.vad.detected()
    }
}
