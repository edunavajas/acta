//! Imagen del portapapeles en Windows y Linux (X11 y Wayland) con `arboard`.

use crate::image_ops::Frame;
use crate::platform::{ClipboardWatch, PlatformResult, err};
use crate::wire::ErrorCode;
use arboard::{Clipboard, ImageData};
use std::hash::{DefaultHasher, Hash, Hasher};

pub struct SystemClipboard {
    clipboard: Clipboard,
    /// Huella de la última imagen vista: la que ya estaba no es de la reunión.
    seen: Option<u64>,
}

fn fingerprint(image: &ImageData<'_>) -> u64 {
    let mut h = DefaultHasher::new();
    (image.width, image.height, &image.bytes).hash(&mut h);
    h.finish()
}

impl SystemClipboard {
    pub fn new() -> PlatformResult<Self> {
        let mut clipboard = Clipboard::new().map_err(|e| err(ErrorCode::Unsupported, format!("portapapeles: {e}")))?;
        let seen = clipboard.get_image().ok().map(|i| fingerprint(&i));
        Ok(Self { clipboard, seen })
    }
}

impl ClipboardWatch for SystemClipboard {
    fn poll(&mut self) -> PlatformResult<Option<Frame>> {
        // Sin imagen (texto, vacío, ocupado por otra app) no hay nada que hacer.
        let Ok(image) = self.clipboard.get_image() else { return Ok(None) };
        let now = Some(fingerprint(&image));
        if std::mem::replace(&mut self.seen, now) == now {
            return Ok(None);
        }
        let rgb = image.bytes.as_chunks::<4>().0.iter().flat_map(|p| [p[0], p[1], p[2]]).collect();
        let side = |n: usize| u32::try_from(n).unwrap_or(0);
        Ok(Some(Frame { width: side(image.width), height: side(image.height), rgb }).filter(|f| f.width > 0 && f.height > 0))
    }
}
