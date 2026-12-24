//! Salida de los modelos → ficheros del contrato. Port de `AsrMapping`,
//! `Embeddings` y `DiarMapping` (`Transcription.swift`).

use crate::wire::{AsrSegmentWire, AsrWordWire, DiarizationFile, DiarizationTurnWire, DiarizedSpeakerWire};

const MAX_GAP_S: f64 = 0.8;
const MAX_SEGMENT_S: f64 = 15.0;

/// Trozo de palabra con su tiempo, en segundos.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub text: String,
    pub start: f64,
    pub end: f64,
}

pub fn ms(s: f64) -> u64 {
    (s * 1_000.0).round().max(0.0) as u64
}

/// Un trozo que empieza por espacio o «▁» abre palabra; la puntuación suelta
/// se pega a la anterior.
fn words(tokens: &[Token]) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    for t in tokens {
        let opens = t.text.starts_with([' ', '▁']);
        let text = t.text.replace('▁', " ").trim().to_owned();
        if text.is_empty() {
            continue;
        }
        let punctuation = !text.chars().any(char::is_alphanumeric);
        match out.last_mut() {
            Some(last) if !opens || punctuation => {
                last.text.push_str(&text);
                last.end = last.end.max(t.end);
            }
            _ => out.push(Token { text, ..t.clone() }),
        }
    }
    out
}

/// Palabras → segmentos: corta al acabar la frase, en las pausas y si se alarga.
pub fn segments(tokens: &[Token]) -> Vec<AsrSegmentWire> {
    let mut out = Vec::new();
    let mut current: Vec<Token> = Vec::new();
    let mut flush = |current: &mut Vec<Token>| {
        if let (Some(first), Some(last)) = (current.first(), current.last()) {
            out.push(AsrSegmentWire {
                start_ms: ms(first.start),
                end_ms: ms(last.end),
                text: current.iter().map(|w| w.text.as_str()).collect::<Vec<_>>().join(" "),
                confidence: None,
                words: current
                    .iter()
                    .map(|w| AsrWordWire { start_ms: ms(w.start), end_ms: ms(w.end), text: w.text.clone() })
                    .collect(),
            });
        }
        current.clear();
    };
    for w in words(tokens) {
        if let (Some(first), Some(last)) = (current.first(), current.last())
            && (w.start - last.end > MAX_GAP_S || w.end - first.start > MAX_SEGMENT_S)
        {
            flush(&mut current);
        }
        let ends = w.text.ends_with(['.', '?', '!', '…']);
        current.push(w);
        if ends {
            flush(&mut current);
        }
    }
    flush(&mut current);
    out
}

pub fn normalized(v: &[f32]) -> Vec<f32> {
    let n = v.iter().map(|x| x * x).sum::<f32>().sqrt();
    if n > 0.0 { v.iter().map(|x| x / n).collect() } else { v.to_vec() }
}

/// Turno de una voz, en segundos.
#[derive(Debug, Clone, PartialEq)]
pub struct Turn {
    pub speaker: i32,
    pub start: f64,
    pub end: f64,
}

/// Turnos ordenados y sin solapes: cada instante es de una sola voz.
pub fn exclusive(mut turns: Vec<Turn>) -> Vec<Turn> {
    turns.sort_by(|a, b| a.start.total_cmp(&b.start));
    let mut out: Vec<Turn> = Vec::new();
    for mut t in turns {
        if let Some(last) = out.last() {
            t.start = t.start.max(last.end);
        }
        if t.end > t.start {
            out.push(t);
        }
    }
    out
}

/// Voces en orden de aparición, con el tiempo que habla cada una.
pub fn speakers(turns: &[Turn]) -> Vec<(i32, f64)> {
    let mut out: Vec<(i32, f64)> = Vec::new();
    for t in turns {
        match out.iter_mut().find(|(s, _)| *s == t.speaker) {
            Some((_, total)) => *total += t.end - t.start,
            None => out.push((t.speaker, t.end - t.start)),
        }
    }
    out
}

pub fn diarization_file(model: &str, turns: &[Turn], embeddings: &[(i32, Vec<f32>)]) -> DiarizationFile {
    let label = |s: i32| format!("S{}", s + 1);
    DiarizationFile {
        embedding_model: model.into(),
        turns: turns
            .iter()
            .map(|t| DiarizationTurnWire { label: label(t.speaker), start_ms: ms(t.start), end_ms: ms(t.end) })
            .collect(),
        speakers: speakers(turns)
            .into_iter()
            .map(|(s, total)| DiarizedSpeakerWire {
                label: label(s),
                embedding: embeddings.iter().find(|(e, _)| *e == s).map(|(_, v)| normalized(v)).unwrap_or_default(),
                total_ms: ms(total),
            })
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(text: &str, start: f64, end: f64) -> Token {
        Token { text: text.into(), start, end }
    }

    #[test]
    fn tokens_become_words_and_sentences_with_times() {
        let s = segments(&[
            t(" Ho", 0.1, 0.2),
            t("la", 0.2, 0.4),
            t(",", 0.4, 0.4),
            t("▁equipo", 0.5, 0.9),
            t(".", 0.9, 1.0),
            t(" Empezamos", 1.2, 1.8),
            t(" tarde", 3.0, 3.4),
        ]);
        let texts: Vec<&str> = s.iter().map(|s| s.text.as_str()).collect();
        assert_eq!(texts, ["Hola, equipo.", "Empezamos", "tarde"], "frase y pausa cortan");
        assert_eq!((s[0].start_ms, s[0].end_ms), (100, 1_000));
        assert_eq!(s[0].words.len(), 2);
    }

    #[test]
    fn a_long_sentence_is_split() {
        let tokens: Vec<Token> = (0..40).map(|i| t(" palabra", f64::from(i) * 0.5, f64::from(i) * 0.5 + 0.4)).collect();
        let s = segments(&tokens);
        assert!(s.len() >= 2 && s.iter().all(|s| s.end_ms - s.start_ms <= 15_000));
    }

    #[test]
    fn turns_never_overlap_and_speakers_keep_their_order() {
        let turn = |speaker, start, end| Turn { speaker, start, end };
        let turns = exclusive(vec![turn(1, 4.0, 9.0), turn(0, 0.0, 5.0), turn(0, 6.0, 7.0)]);
        assert_eq!(turns, [turn(0, 0.0, 5.0), turn(1, 5.0, 9.0)]);
        let f = diarization_file("m", &turns, &[(1, vec![3.0, 4.0])]);
        assert_eq!(f.speakers.iter().map(|s| (s.label.as_str(), s.total_ms)).collect::<Vec<_>>(), [("S1", 5_000), ("S2", 4_000)]);
        assert_eq!(f.speakers[1].embedding, [0.6, 0.8]);
    }
}
