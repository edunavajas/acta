//! Mezcla varias fuentes de 16 kHz en una sola pista que avanza con el reloj:
//! si una app deja de sonar se rellena con silencio, y la pista del sistema
//! dura lo mismo que la del micrófono.

use std::collections::{BTreeMap, VecDeque};
use std::time::Instant;

const RATE: u128 = crate::assemble::OUTPUT_SAMPLE_RATE as u128;
/// Colchón antes de empezar a leer una fuente, para absorber su llegada a saltos.
const PREBUFFER: usize = 1_600;
/// Más retraso que esto se tira: la fuente va más rápida que el reloj.
const MAX_LAG: usize = 16_000;

#[derive(Default)]
struct Input {
    samples: VecDeque<i16>,
    playing: bool,
}

pub struct Mixer {
    origin: Instant,
    emitted: u128,
    inputs: BTreeMap<u32, Input>,
}

impl Mixer {
    pub fn new(now: Instant) -> Self {
        Self { origin: now, emitted: 0, inputs: BTreeMap::new() }
    }

    /// Al volver de una pausa: la pista sigue desde ahora, sin hueco.
    pub fn restart(&mut self, now: Instant) {
        self.origin = now;
        self.emitted = 0;
        self.inputs.values_mut().for_each(|i| *i = Input::default());
    }

    pub fn push(&mut self, input: u32, samples: &[i16]) {
        let input = self.inputs.entry(input).or_default();
        input.samples.extend(samples);
        let excess = input.samples.len().saturating_sub(MAX_LAG);
        input.samples.drain(..excess);
    }

    pub fn remove(&mut self, input: u32) {
        self.inputs.remove(&input);
    }

    /// Lo que toca emitir hasta `now`.
    pub fn pull(&mut self, now: Instant) -> Vec<i16> {
        let due = now.saturating_duration_since(self.origin).as_micros() * RATE / 1_000_000;
        let want = usize::try_from(due.saturating_sub(self.emitted)).unwrap_or(0);
        self.emitted += want as u128;
        let mut mix = vec![0i32; want];
        for input in self.inputs.values_mut() {
            if !input.playing && input.samples.len() < PREBUFFER {
                continue;
            }
            input.playing = true;
            let take = want.min(input.samples.len());
            for (m, s) in mix.iter_mut().zip(input.samples.drain(..take)) {
                *m += i32::from(s);
            }
            if take < want {
                input.playing = false;
            }
        }
        mix.into_iter().map(|s| s.clamp(i32::from(i16::MIN), i32::from(i16::MAX)) as i16).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn after(t: Instant, ms: u64) -> Instant {
        t + Duration::from_millis(ms)
    }

    #[test]
    fn silence_fills_the_time_when_nothing_plays() {
        let t = Instant::now();
        let mut m = Mixer::new(t);
        assert_eq!(m.pull(after(t, 1_000)), vec![0; 16_000]);
        assert!(m.pull(after(t, 1_000)).is_empty());
    }

    #[test]
    fn two_apps_are_added_and_never_overflow() {
        let t = Instant::now();
        let mut m = Mixer::new(t);
        m.push(1, &[20_000; 1_600]);
        m.push(2, &[20_000; 1_600]);
        assert_eq!(m.pull(after(t, 100)), vec![i16::MAX; 1_600]);
        m.push(1, &[100; 1_600]);
        m.remove(2);
        assert_eq!(m.pull(after(t, 200)), vec![100; 1_600]);
    }

    #[test]
    fn a_source_waits_for_its_cushion_and_the_length_still_follows_the_clock() {
        let t = Instant::now();
        let mut m = Mixer::new(t);
        m.push(1, &[7; 800]);
        assert_eq!(m.pull(after(t, 50)), vec![0; 800], "aún sin colchón");
        m.push(1, &[7; 800]);
        assert_eq!(m.pull(after(t, 150)), vec![7; 1_600]);
        m.restart(after(t, 5_000));
        assert_eq!(m.pull(after(t, 5_010)).len(), 160, "la pausa no deja hueco");
    }

    #[test]
    fn a_source_that_runs_ahead_does_not_grow_without_limit() {
        let mut m = Mixer::new(Instant::now());
        m.push(1, &vec![1; 100_000]);
        assert_eq!(m.inputs[&1].samples.len(), MAX_LAG);
    }
}
