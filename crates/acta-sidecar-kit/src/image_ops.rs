//! Imagen → JPEG, dHash y firma 64×36, y la espera a que se estabilice una
//! diapositiva. Mismas constantes que `ScreenShareCapture.swift`; la firma se
//! compara con [`Thumb`] de `acta-audio`, que ya la usa la app.

use acta_audio::supervisor::gate::Thumb;
use image::codecs::jpeg::JpegEncoder;
use image::imageops::{self, FilterType};
use image::{ExtendedColorType, RgbImage};
use std::collections::VecDeque;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// Fotograma en RGB de 8 bits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

/// Orden de los bytes de cada píxel que entrega el sistema.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PixelOrder {
    Bgrx,
    Rgbx,
    Bgr,
    Rgb,
}

impl Frame {
    /// Copia un búfer con filas de `stride` bytes. `None` si no cuadra.
    pub fn from_pixels(width: u32, height: u32, stride: usize, order: PixelOrder, data: &[u8]) -> Option<Self> {
        let bpp = if matches!(order, PixelOrder::Bgrx | PixelOrder::Rgbx) { 4 } else { 3 };
        let (w, h) = (width as usize, height as usize);
        let row = w.checked_mul(bpp)?;
        if w == 0 || h == 0 || stride < row || data.len() < stride.checked_mul(h - 1)?.checked_add(row)? {
            return None;
        }
        let bgr = matches!(order, PixelOrder::Bgrx | PixelOrder::Bgr);
        let mut rgb = Vec::with_capacity(w * h * 3);
        for y in 0..h {
            for p in data[y * stride..y * stride + row].chunks_exact(bpp) {
                rgb.extend_from_slice(&if bgr { [p[2], p[1], p[0]] } else { [p[0], p[1], p[2]] });
            }
        }
        Some(Self { width, height, rgb })
    }

    /// Todo del mismo color: la app no ha pintado o el sistema la oculta.
    pub fn is_blank(&self) -> bool {
        self.rgb.first_chunk::<3>().is_none_or(|first| self.rgb.as_chunks::<3>().0.iter().all(|p| p == first))
    }
}

#[derive(Debug, Clone)]
pub struct Encoded {
    pub jpeg: Vec<u8>,
    pub phash: u64,
    pub thumb: String,
    pub width: u32,
    pub height: u32,
}

fn gray(image: &RgbImage, w: u32, h: u32) -> Vec<u8> {
    imageops::grayscale(&imageops::resize(image, w, h, FilterType::Triangle)).into_raw()
}

/// dHash de 64 bits: gris 9×8, bit = píxel izquierdo más claro que el derecho.
pub fn dhash(gray9x8: &[u8]) -> u64 {
    gray9x8.as_chunks::<9>().0.iter().take(8).flat_map(|row| row.windows(2)).fold(0, |h, p| (h << 1) | u64::from(p[0] > p[1]))
}

/// Reduce al ancho pedido (nunca agranda) y calcula JPEG y firmas.
pub fn encode(frame: Frame, max_width: u32, quality: u8) -> Option<Encoded> {
    let mut image = RgbImage::from_raw(frame.width, frame.height, frame.rgb)?;
    if max_width > 0 && image.width() > max_width {
        let h = (u64::from(image.height()) * u64::from(max_width) / u64::from(image.width())).max(1);
        image = imageops::resize(&image, max_width, u32::try_from(h).ok()?, FilterType::Triangle);
    }
    let mut jpeg = Vec::new();
    JpegEncoder::new_with_quality(&mut jpeg, quality)
        .encode(image.as_raw(), image.width(), image.height(), ExtendedColorType::Rgb8)
        .ok()?;
    let thumb = gray(&image, 64, 36).iter().fold(String::with_capacity(4_608), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    });
    Some(Encoded { jpeg, phash: dhash(&gray(&image, 9, 8)), thumb, width: image.width(), height: image.height() })
}

/// Decide cuándo un fotograma es una diapositiva nueva y estable.
pub struct SlideDetector {
    threshold: u32,
    stable_frames: u32,
    last_saved: Option<(u64, String)>,
    previous: Option<(u64, String)>,
    run: u32,
}

/// Bits de dHash que cambian solo por ruido (compresión, cursor).
const NOISE_BITS: u32 = 4;

fn differs(a: &(u64, String), b: &(u64, String), limit: u32) -> bool {
    if (a.0 ^ b.0).count_ones() >= limit {
        return true;
    }
    match (Thumb::parse(&a.1), Thumb::parse(&b.1)) {
        (Some(x), Some(y)) => x.is_slide_change(&y),
        _ => false,
    }
}

impl SlideDetector {
    pub fn new(threshold: u32, stable_frames: u32) -> Self {
        Self { threshold: threshold.max(1), stable_frames: stable_frames.max(1), last_saved: None, previous: None, run: 0 }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.threshold, self.stable_frames);
    }

    /// `true` = guardar este fotograma.
    pub fn observe(&mut self, phash: u64, thumb: &str) -> bool {
        let now = (phash, thumb.to_owned());
        self.run = if self.previous.as_ref().is_some_and(|p| !differs(p, &now, NOISE_BITS)) { self.run + 1 } else { 1 };
        self.previous = Some(now.clone());
        if self.run < self.stable_frames || self.last_saved.as_ref().is_some_and(|s| !differs(s, &now, self.threshold)) {
            return false;
        }
        self.last_saved = Some(now);
        true
    }
}

#[derive(Debug, Clone)]
pub struct RingFrame {
    pub at_unix_ms: i64,
    pub image: Encoded,
}

/// Últimos segundos de pantalla, para el botón y las palabras clave.
pub struct FrameRing {
    window_ms: i64,
    frames: VecDeque<RingFrame>,
}

impl FrameRing {
    pub fn new(seconds: u32) -> Self {
        Self { window_ms: i64::from(seconds.max(1)) * 1_000, frames: VecDeque::new() }
    }

    pub fn push(&mut self, f: RingFrame) {
        let cutoff = f.at_unix_ms - self.window_ms;
        self.frames.push_back(f);
        self.frames.retain(|f| f.at_unix_ms >= cutoff);
    }

    pub fn nearest(&self, at: i64) -> Option<&RingFrame> {
        self.frames
            .iter()
            .min_by_key(|f| (f.at_unix_ms - at).abs())
            .filter(|f| (f.at_unix_ms - at).abs() <= self.window_ms + 5_000)
    }
}

/// Escribe por fichero temporal y renombrado: nunca queda uno a medias.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut tmp = path.as_os_str().to_owned();
    tmp.push(".tmp");
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Guarda un PNG (iconos de apps) a partir de RGBA.
pub fn write_png(path: &Path, width: u32, height: u32, rgba: &[u8]) -> std::io::Result<()> {
    let mut png = Vec::new();
    image::ImageEncoder::write_image(
        image::codecs::png::PngEncoder::new(&mut png),
        rgba,
        width,
        height,
        image::ExtendedColorType::Rgba8,
    )
    .map_err(std::io::Error::other)?;
    write_atomic(path, &png)
}

/// `<dir>/<ms>-<motivo>.jpg`, sin pisar uno que ya exista.
pub fn free_name(dir: &Path, stem: &str) -> PathBuf {
    let first = dir.join(format!("{stem}.jpg"));
    if !first.exists() {
        return first;
    }
    (1..).map(|n| dir.join(format!("{stem}-{n}.jpg"))).find(|p| !p.exists()).unwrap_or(first)
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
pub(crate) mod tests {
    use super::*;

    /// Diapositiva de prueba: fondo claro y «texto» repartido según `seed`.
    pub(crate) fn slide(seed: u32) -> Frame {
        let (w, h) = (1_280u32, 720u32);
        let mut rgb = vec![240u8; (w * h * 3) as usize];
        for line in 0..12 {
            for block in 0..20 {
                if (line * 7 + block * 13 + seed * 31) % 5 < 2 {
                    for y in 0..20 {
                        for x in 0..40 {
                            let i = (((60 + line * 50 + y) * w + 80 + block * 55 + x) * 3) as usize;
                            rgb[i..i + 3].copy_from_slice(&[20, 20, 20]);
                        }
                    }
                }
            }
        }
        Frame { width: w, height: h, rgb }
    }

    #[test]
    fn pixels_are_reordered_and_padding_ignored() {
        let data = [3, 2, 1, 255, 6, 5, 4, 255, 0, 0, 0, 0, 9, 8, 7, 255, 12, 11, 10, 255];
        let f = Frame::from_pixels(2, 2, 12, PixelOrder::Bgrx, &data).unwrap();
        assert_eq!(f.rgb, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert!(Frame::from_pixels(2, 3, 12, PixelOrder::Bgrx, &data).is_none(), "búfer corto");
        assert!(!f.is_blank());
        assert!(Frame { width: 2, height: 1, rgb: vec![0; 6] }.is_blank());
    }

    #[test]
    fn encoding_shrinks_and_gives_a_signature_the_app_understands() {
        let e = encode(slide(1), 640, 80).unwrap();
        assert_eq!((e.width, e.height), (640, 360));
        assert_eq!(&e.jpeg[..2], [0xff, 0xd8]);
        assert!(Thumb::parse(&e.thumb).is_some());
        assert_eq!(encode(slide(1), 4_000, 80).unwrap().width, 1_280, "nunca se agranda");
    }

    #[test]
    fn a_new_slide_is_saved_once_when_it_settles() {
        let (a, b) = (encode(slide(1), 0, 80).unwrap(), encode(slide(2), 0, 80).unwrap());
        let mut d = SlideDetector::new(10, 2);
        let seen: Vec<bool> =
            [&a, &a, &a, &b, &b, &b].iter().map(|e| d.observe(e.phash, &e.thumb)).collect();
        assert_eq!(seen, [false, true, false, false, true, false]);
        d.reset();
        assert!(!d.observe(b.phash, &b.thumb));
        assert!(d.observe(b.phash, &b.thumb), "tras reiniciar vuelve a contar");
    }

    #[test]
    fn the_ring_forgets_old_frames_and_finds_the_nearest() {
        let image = encode(slide(1), 64, 80).unwrap();
        let mut ring = FrameRing::new(20);
        for s in 0..40 {
            ring.push(RingFrame { at_unix_ms: s * 1_000, image: image.clone() });
        }
        assert_eq!(ring.nearest(30_400).unwrap().at_unix_ms, 30_000);
        assert_eq!(ring.nearest(5_000).unwrap().at_unix_ms, 19_000);
        assert!(ring.nearest(200_000).is_none());
    }
}
