//! Transcripción y voces con los modelos de verdad. Ignorado por defecto porque
//! descarga ~700 MB; el CI de Windows y Linux lo ejecuta con `--ignored`.
//!
//! `ACTA_SPEECH_WAV` (16 kHz) y `ACTA_SPEECH_TEXT` (lo que dice) vienen de fuera;
//! `ACTA_SPEECH_VOICES` es cuántas personas hablan.
#![cfg(feature = "speech")]
#![allow(clippy::unwrap_used)]

use acta_sidecar_kit::speech::{SpeechService, models, sherpa::SherpaEngine};
use acta_sidecar_kit::wire::{AsrFile, AsrTranscribeArgs, DiarizationFile, DiarizeRunArgs};
use std::sync::{Arc, mpsc::sync_channel};

fn words(s: &str) -> Vec<String> {
    s.to_lowercase().split(|c: char| !c.is_alphanumeric()).filter(|w| !w.is_empty()).map(str::to_owned).collect()
}

/// Tasa de error por palabra: distancia de edición / palabras esperadas.
fn wer(expected: &str, got: &str) -> f64 {
    let (e, g) = (words(expected), words(got));
    let mut row: Vec<usize> = (0..=g.len()).collect();
    for (i, a) in e.iter().enumerate() {
        let mut diagonal = row[0];
        row[0] = i + 1;
        for (j, b) in g.iter().enumerate() {
            let substitution = diagonal + usize::from(a != b);
            diagonal = row[j + 1];
            row[j + 1] = substitution.min(row[j] + 1).min(row[j + 1] + 1);
        }
    }
    row[g.len()] as f64 / e.len().max(1) as f64
}

#[test]
#[ignore = "descarga ~700 MB de modelos; necesita ACTA_SPEECH_WAV"]
fn transcribes_and_separates_voices_with_the_real_models() {
    let var = |k: &str| std::env::var(k).unwrap_or_else(|_| panic!("falta {k}"));
    let (wav_path, expected) = (var("ACTA_SPEECH_WAV"), var("ACTA_SPEECH_TEXT"));
    let voices: u32 = var("ACTA_SPEECH_VOICES").parse().unwrap();
    let dir = tempfile::tempdir().unwrap();
    let out_path = |n: &str| dir.path().join(n).to_string_lossy().into_owned();
    let service = SpeechService::new(Arc::new(SherpaEngine::new(models::default_root())));
    let (tx, rx) = sync_channel(10_000);
    std::thread::spawn(move || while rx.recv().is_ok() {});

    let started = std::time::Instant::now();
    let asr = AsrTranscribeArgs {
        job_id: "a".into(),
        wav_path: wav_path.clone(),
        out_path: out_path("asr.json"),
        language: Some("es".into()),
        model: "parakeet-tdt-0.6b-v3".into(),
    };
    let r = service.transcribe(&asr, &tx).unwrap();
    let file: AsrFile = serde_json::from_slice(&std::fs::read(&r.out_path).unwrap()).unwrap();
    let got = file.segments.iter().map(|s| s.text.as_str()).collect::<Vec<_>>().join(" ");
    println!("esperado: {expected}\nobtenido: {got}\nWER: {:.3}, {:?}", wer(&expected, &got), started.elapsed());
    for s in &file.segments {
        println!("  {:>6}-{:>6} {}", s.start_ms, s.end_ms, s.text);
    }

    let started = std::time::Instant::now();
    let diarize = DiarizeRunArgs {
        job_id: "d".into(),
        wav_path,
        out_path: out_path("diar.json"),
        num_speakers: None,
        min_speakers: None,
        max_speakers: None,
    };
    let r = service.diarize(&diarize, &tx).unwrap();
    let file: DiarizationFile = serde_json::from_slice(&std::fs::read(&r.out_path).unwrap()).unwrap();
    println!("voces: {} (esperadas {voices}), {:?}", r.speakers, started.elapsed());
    for t in &file.turns {
        println!("  {} {:>6}-{:>6}", t.label, t.start_ms, t.end_ms);
    }
    assert!(wer(&expected, &got) < 0.25);
    assert_eq!(r.speakers, voices);
    assert!(file.speakers.iter().all(|s| s.embedding.len() == 256));
}

#[test]
fn word_error_rate_counts_what_differs() {
    assert!(wer("Hola, equipo", "hola equipo.").abs() < f64::EPSILON);
    assert!((wer("uno dos tres cuatro", "uno tres cuatro") - 0.25).abs() < 1e-9);
}
