//! Sidecar de Windows (acta-win): protocolo JSON por líneas por stdin/stdout, el
//! mismo transporte que acta-mac (docs/01-arquitectura.md §4). Aquí solo está lo
//! que habla con Windows; el protocolo, la detección, las capturas y la voz son
//! de `acta-sidecar-kit`, compartido con Linux.

#![deny(clippy::zombie_processes)]

#[cfg(windows)]
mod apps;
#[cfg(windows)]
mod capture;
#[cfg(windows)]
mod devices;
#[cfg(windows)]
mod platform;
#[cfg(windows)]
mod priority;
#[cfg(windows)]
mod processes;
#[cfg(windows)]
mod screen;
#[cfg(windows)]
mod uia;

use std::process::ExitCode;

#[cfg(windows)]
fn main() -> ExitCode {
    use std::sync::Arc;
    platform::use_physical_pixels();
    priority::yield_to_the_meeting();
    let platform = Arc::new(platform::WinPlatform);
    let services = acta_sidecar_kit::services::KitServices::new(platform, acta_sidecar_kit::speech::default_engine());
    acta_sidecar_kit::server::run(capture::WinLauncher, Box::new(services), priority::urgent)
}

/// Solo funciona en Windows; fuera, el binario existe para que el workspace
/// compile y lo dice.
#[cfg(not(windows))]
fn main() -> ExitCode {
    eprintln!("acta-win: este sidecar solo funciona en Windows");
    ExitCode::FAILURE
}
