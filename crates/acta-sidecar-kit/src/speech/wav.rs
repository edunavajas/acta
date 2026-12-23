//! Lectura de WAV por tramos: una reunión de 4 h no se carga entera.

use super::RATE;
use super::plan::Span;
use std::io::BufReader;
use std::path::Path;

pub struct Wav {
    reader: hound::WavReader<BufReader<std::fs::File>>,
    channels: usize,
    float: bool,
    scale: f32,
}

impl Wav {
    /// Las pistas de acta son mono o estéreo a 16 kHz; otra frecuencia se rechaza.
    pub fn open(path: &Path) -> Result<Self, String> {
        let reader = hound::WavReader::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let spec = reader.spec();
        if spec.sample_rate as usize != RATE || spec.channels == 0 {
            return Err(format!("{}: se esperaban {RATE} Hz y hay {} Hz", path.display(), spec.sample_rate));
        }
        let float = spec.sample_format == hound::SampleFormat::Float;
        let scale = if float { 1.0 } else { 1.0 / (1i64 << (spec.bits_per_sample - 1)) as f32 };
        Ok(Self { channels: usize::from(spec.channels), reader, float, scale })
    }

    /// Muestras por canal.
    pub fn len(&self) -> usize {
        self.reader.duration() as usize
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn read(&mut self, span: Span) -> Result<Vec<f32>, String> {
        let end = span.end.min(self.len());
        let count = end.saturating_sub(span.start) * self.channels;
        if count == 0 {
            return Ok(vec![]);
        }
        self.reader.seek(span.start as u32).map_err(|e| e.to_string())?;
        let scale = self.scale;
        let raw: Result<Vec<f32>, _> = if self.float {
            self.reader.samples::<f32>().take(count).collect()
        } else {
            self.reader.samples::<i32>().take(count).map(|s| s.map(|s| s as f32 * scale)).collect()
        };
        let raw = raw.map_err(|e| e.to_string())?;
        if self.channels == 1 {
            return Ok(raw);
        }
        Ok(raw.chunks_exact(self.channels).map(|f| f.iter().sum::<f32>() / f.len() as f32).collect())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn write(path: &Path, rate: u32, channels: u16, samples: &[i16]) {
        let spec = hound::WavSpec { channels, sample_rate: rate, bits_per_sample: 16, sample_format: hound::SampleFormat::Int };
        let mut w = hound::WavWriter::create(path, spec).unwrap();
        samples.iter().for_each(|s| w.write_sample(*s).unwrap());
        w.finalize().unwrap();
    }

    #[test]
    fn reads_only_the_span_and_mixes_channels() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.wav");
        write(&path, 16_000, 2, &[0, 0, 16_384, 0, -16_384, -16_384, 8_192, 8_192]);
        let mut w = Wav::open(&path).unwrap();
        assert_eq!(w.len(), 4);
        assert_eq!(w.read(Span { start: 1, end: 3 }).unwrap(), [0.25, -0.5]);
        assert_eq!(w.read(Span { start: 3, end: 99 }).unwrap(), [0.25]);
        assert!(w.read(Span { start: 9, end: 99 }).unwrap().is_empty());
        write(&path, 48_000, 1, &[0]);
        assert!(Wav::open(&path).is_err());
    }
}
