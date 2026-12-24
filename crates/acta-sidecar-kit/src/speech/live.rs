//! Transcripción en directo: por cada pista, junta lo que se dice desde la
//! última pausa y lo vuelve a transcribir cada poco. En la pausa (o a los
//! 13,5 s) la frase queda cerrada (`is_final`).
//!
//! Si el equipo va justo se transcribe menos a menudo: nunca se gasta más de un
//! tercio del tiempo en los provisionales, y la grabación no espera a nadie.

use super::plan::MAX_SPAN;
use super::{LiveVad, RATE, SpeechEngine};
use crate::protocol::{Outgoing, TrackName, now_unix_ms, wire_event};
use crate::wire::{AsrPartialEvent, Event};
use std::sync::mpsc::{Receiver, SyncSender};
use std::time::{Duration, Instant};

const PARTIAL_EVERY: Duration = Duration::from_millis(1_200);
/// Se conserva antes de la voz para no perder la primera sílaba.
const PREROLL: usize = RATE / 2;
/// Menos que esto no se transcribe: suele ser un ruido.
const MIN_SPEECH: usize = RATE * 2 / 5;

pub struct Utterance {
    track: TrackName,
    vad: Box<dyn LiveVad>,
    buffer: Vec<f32>,
    speaking: bool,
    spoken: usize,
    next_partial: Instant,
    last_text: String,
}

impl Utterance {
    pub fn new(track: TrackName, vad: Box<dyn LiveVad>) -> Self {
        Self { track, vad, buffer: Vec::new(), speaking: false, spoken: 0, next_partial: Instant::now(), last_text: String::new() }
    }

    /// Añade audio y devuelve lo que haya que enseñar.
    pub fn push(&mut self, samples: &[f32], engine: &dyn SpeechEngine, now: Instant) -> Option<AsrPartialEvent> {
        self.buffer.extend_from_slice(samples);
        let was = std::mem::replace(&mut self.speaking, self.vad.accept(samples));
        if self.speaking {
            self.spoken += samples.len();
            if !was {
                self.next_partial = now + PARTIAL_EVERY;
            }
        }
        if self.speaking && self.buffer.len() < MAX_SPAN {
            if now < self.next_partial {
                return None;
            }
            return self.decode(engine, now, false);
        }
        if was || self.speaking {
            let event = if self.spoken >= MIN_SPEECH { self.decode(engine, now, true) } else { None };
            self.buffer.clear();
            self.spoken = 0;
            self.last_text.clear();
            return event;
        }
        let extra = self.buffer.len().saturating_sub(PREROLL);
        self.buffer.drain(..extra);
        None
    }

    fn decode(&mut self, engine: &dyn SpeechEngine, now: Instant, is_final: bool) -> Option<AsrPartialEvent> {
        let started = Instant::now();
        let text = engine.transcribe(&self.buffer).map_err(|e| eprintln!("sidecar: en directo: {e}")).ok()?.text;
        self.next_partial = now + PARTIAL_EVERY.max(started.elapsed() * 3);
        if text.is_empty() || (!is_final && text == self.last_text) {
            return None;
        }
        self.last_text.clone_from(&text);
        let track = match self.track {
            TrackName::Mic => crate::wire::TrackName::Mic,
            TrackName::System => crate::wire::TrackName::System,
        };
        Some(AsrPartialEvent { track, text, at_unix_ms: now_unix_ms(), is_final })
    }
}

/// Termina cuando se quita el `tap` (`asr.live.stop`).
pub fn run(rx: &Receiver<(TrackName, Vec<i16>)>, mut tracks: Vec<Utterance>, engine: &dyn SpeechEngine, out: &SyncSender<Outgoing>) {
    while let Ok((track, first)) = rx.recv() {
        let mut batch = vec![(track, first)];
        // Lo que se acumuló mientras se transcribía va junto.
        batch.extend(rx.try_iter());
        for u in &mut tracks {
            let samples: Vec<f32> =
                batch.iter().filter(|(t, _)| *t == u.track).flat_map(|(_, s)| s).map(|s| f32::from(*s) / 32_768.0).collect();
            if samples.is_empty() {
                continue;
            }
            if let Some(event) = u.push(&samples, engine, Instant::now())
                && out.send(wire_event(&Event::AsrPartial(event))).is_err()
            {
                return;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::speech::tests::{FakeEngine, LoudVad};

    #[test]
    fn partials_while_speaking_and_a_final_one_at_the_pause() {
        let engine = FakeEngine::default();
        let mut u = Utterance::new(TrackName::Mic, Box::new(LoudVad));
        let t = Instant::now();
        let at = |ms| t + Duration::from_millis(ms);
        assert!(u.push(&vec![0.0; RATE], &engine, at(0)).is_none());
        assert_eq!(u.buffer.len(), PREROLL, "el silencio no se acumula");
        assert!(u.push(&vec![0.5; RATE], &engine, at(1_000)).is_none(), "todavía no toca");
        let partial = u.push(&vec![0.5; RATE], &engine, at(2_300));
        assert!(partial.as_ref().is_some_and(|p| !p.is_final && !p.text.is_empty()));
        let last = u.push(&vec![0.0; RATE], &engine, at(3_300));
        assert!(last.is_some_and(|p| p.is_final));
        assert!(u.buffer.is_empty());
    }

    #[test]
    fn a_click_is_not_a_sentence_and_a_monologue_is_closed_in_time() {
        let engine = FakeEngine::default();
        let mut u = Utterance::new(TrackName::System, Box::new(LoudVad));
        let t = Instant::now();
        u.push(&[0.5; 1_000], &engine, t);
        assert!(u.push(&vec![0.0; RATE], &engine, t).is_none());
        let closed = (1..20).find_map(|s| {
            u.push(&vec![0.5; RATE], &engine, t + Duration::from_secs(s)).filter(|p| p.is_final).map(|_| s)
        });
        assert_eq!(closed, Some(14));
    }
}
