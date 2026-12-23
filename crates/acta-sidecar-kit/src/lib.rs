//! # acta-sidecar-kit
//!
//! Lo que comparten los sidecars de Windows (`acta-win`) y Linux
//! (`acta-linux`). Hablan el mismo protocolo v1 que `acta-mac`, así que la app
//! usa los mismos adaptadores (`acta-mac-bridge`) en los tres sistemas.
//!
//! Aquí no hay llamadas al sistema: lo específico entra por los traits de
//! [`platform`] y de [`session::TrackLauncher`].
//!
//! | módulo | qué hace |
//! |---|---|
//! | `session`, `services`, `server` | comandos y respuestas del protocolo |
//! | `track`, `assemble`, `resample`, `mixer` | audio a frames de 100 ms |
//! | `detect`, `matching` | señales `detect.signal` |
//! | `ax`, `teams`, `speakers` | roster y hablante activo de Teams |
//! | `screen`, `image_ops`, `clipboard` | capturas y recortes |
//! | `speech` | transcripción, voces y modelos (sherpa-onnx) |
#![deny(clippy::zombie_processes)]

pub mod assemble;
pub mod ax;
pub mod clipboard;
#[cfg(any(windows, target_os = "linux"))]
pub mod clipboard_image;
pub mod detect;
pub mod image_ops;
pub mod matching;
pub mod mixer;
pub mod platform;
pub mod processes;
pub mod protocol;
pub mod resample;
pub mod screen;
pub mod server;
pub mod services;
pub mod session;
pub mod speakers;
pub mod speech;
pub mod teams;
pub mod track;

/// Contrato completo del protocolo (el mismo tipo que usa la app).
pub use acta_mac_bridge::protocol as wire;

/// Bloqueo que no se rompe si otro hilo murió con el cerrojo cogido.
pub fn lock<T>(m: &std::sync::Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}
