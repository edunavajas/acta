//! Sidecar de Linux (acta-linux): protocolo JSON por líneas por stdin/stdout, el
//! mismo transporte que acta-mac (docs/01-arquitectura.md §4). Aquí solo está lo
//! que habla con Linux; el protocolo, la detección, las capturas y la voz son de
//! `acta-sidecar-kit`, compartido con Windows.

#![deny(clippy::zombie_processes)]

#[cfg(target_os = "linux")]
mod apps;
#[cfg(target_os = "linux")]
mod atspi;
#[cfg(target_os = "linux")]
mod capture;
#[cfg(target_os = "linux")]
mod platform;
#[cfg(all(target_os = "linux", feature = "portal"))]
mod portal;
#[cfg(target_os = "linux")]
mod processes;
#[cfg(target_os = "linux")]
mod pulse;
#[cfg(target_os = "linux")]
mod x11;

use std::process::ExitCode;

#[cfg(target_os = "linux")]
fn main() -> ExitCode {
    use std::sync::Arc;
    let platform = Arc::new(platform::LinuxPlatform);
    let services = acta_sidecar_kit::services::KitServices::new(platform, acta_sidecar_kit::speech::default_engine());
    acta_sidecar_kit::server::run(capture::LinuxLauncher, Box::new(services), || {})
}

/// Solo funciona en Linux; fuera, el binario existe para que el workspace
/// compile y lo dice.
#[cfg(not(target_os = "linux"))]
fn main() -> ExitCode {
    eprintln!("acta-linux: este sidecar solo funciona en Linux");
    ExitCode::FAILURE
}
