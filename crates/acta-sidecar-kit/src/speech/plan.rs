//! Tramos de habla → tramos que caben en una pasada del modelo. Los límites
//! son los de `SpeechPlan.swift`: margen antes de la voz para no comerse la
//! primera sílaba, poca cola, y 13,5 s como mucho, cortando en lo más callado.

use super::RATE;

pub const MAX_SPAN: usize = RATE * 27 / 2;
const PREROLL: usize = RATE / 2;
const TAIL: usize = RATE * 3 / 20;
const MIN_DECODE: usize = RATE * 7 / 20;
const QUIET_WINDOW: usize = RATE / 50;

/// Tramo de muestras a 16 kHz.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Span {
    pub start: usize,
    pub end: usize,
}

impl Span {
    pub fn len(self) -> usize {
        self.end.saturating_sub(self.start)
    }
    pub fn is_empty(self) -> bool {
        self.len() == 0
    }
}

/// Márgenes sin pisar al vecino: cada pausa se reparte entre los dos tramos.
pub fn padded(regions: &[Span], total: usize) -> Vec<Span> {
    let mut out: Vec<Span> = regions
        .iter()
        .map(|r| Span { start: r.start.saturating_sub(PREROLL), end: (r.end + TAIL).min(total) })
        .collect();
    for i in 1..out.len() {
        if out[i - 1].end > out[i].start {
            let gap = regions[i].start.saturating_sub(regions[i - 1].end);
            let boundary = regions[i - 1].end + TAIL.min(gap / 2);
            out[i - 1].end = boundary;
            out[i].start = boundary;
        }
    }
    out.retain(|s| s.len() >= MIN_DECODE);
    out
}

/// Parte un tramo largo por la ventana de 20 ms con menos energía de los dos
/// últimos tercios. `samples` son las muestras del tramo.
pub fn cuts(samples: &[f32]) -> Vec<Span> {
    let mut out = Vec::new();
    let mut start = 0;
    while samples.len() - start > MAX_SPAN {
        let (from, to) = (start + MAX_SPAN / 3, start + MAX_SPAN - QUIET_WINDOW);
        let energy = |i: usize| samples[i..i + QUIET_WINDOW].iter().map(|s| s * s).sum::<f32>();
        let cut = (from..to)
            .step_by(QUIET_WINDOW / 2)
            .min_by(|a, b| energy(*a).total_cmp(&energy(*b)))
            .map_or(start + MAX_SPAN, |i| i + QUIET_WINDOW / 2);
        out.push(Span { start, end: cut });
        start = cut;
    }
    out.push(Span { start, end: samples.len() });
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn margins_never_overlap_the_neighbour() {
        let s = |start, end| Span { start, end };
        let got = padded(&[s(100, RATE), s(RATE + 1_000, 3 * RATE), s(10 * RATE, 10 * RATE + 100)], 10 * RATE + 200);
        assert_eq!(got[0], s(0, RATE + 500));
        assert_eq!(got[1], s(RATE + 500, 3 * RATE + TAIL));
        assert_eq!(got[2].start, 10 * RATE - PREROLL);
        assert_eq!(got[2].end, 10 * RATE + 200, "no se pasa del final");
    }

    #[test]
    fn a_long_span_is_cut_in_the_quiet_gap() {
        let mut samples = vec![0.5f32; 20 * RATE];
        samples[9 * RATE..9 * RATE + 1_600].fill(0.0);
        let got = cuts(&samples);
        assert_eq!(got.len(), 2);
        assert!((9 * RATE..9 * RATE + 1_600).contains(&got[0].end), "{got:?}");
        assert_eq!(got[1], Span { start: got[0].end, end: samples.len() });
        assert_eq!(cuts(&samples[..RATE]).len(), 1);
    }
}
