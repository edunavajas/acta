//! [`Platform`] de Linux.

use crate::{apps, atspi, pulse, x11};
use acta_sidecar_kit::ax::AxNode;
use acta_sidecar_kit::clipboard_image::SystemClipboard;
use acta_sidecar_kit::platform::{
    AudioProcess, ClipboardWatch, FrameSource, Platform, PlatformResult, ScreenTarget, WindowInfo, err,
};
use acta_sidecar_kit::wire::{
    DevicesListResult, ErrorCode, InstalledAppWire, PermissionEntry, PermissionName, PermissionStatusName, SystemProfileResult,
};
use std::path::Path;

pub struct LinuxPlatform;

pub fn is_wayland() -> bool {
    let var = |k| std::env::var(k).ok().filter(|v: &String| !v.is_empty());
    match var("XDG_SESSION_TYPE").as_deref() {
        Some("x11") => false,
        Some("wayland") => true,
        _ => var("WAYLAND_DISPLAY").is_some(),
    }
}

fn internal(e: &anyhow::Error) -> acta_sidecar_kit::wire::ProtocolError {
    err(ErrorCode::Internal, format!("{e:#}"))
}

#[cfg(feature = "portal")]
fn portal_ready() -> PermissionStatusName {
    if crate::portal::has_token() { PermissionStatusName::Granted } else { PermissionStatusName::NotDetermined }
}
#[cfg(feature = "portal")]
fn portal_open() -> PlatformResult<Box<dyn FrameSource>> {
    crate::portal::open().map_err(|e| err(ErrorCode::PermissionDenied, format!("el escritorio no ha dejado capturar la pantalla: {e:#}")))
}
#[cfg(not(feature = "portal"))]
fn portal_ready() -> PermissionStatusName {
    PermissionStatusName::Denied
}
#[cfg(not(feature = "portal"))]
fn portal_open() -> PlatformResult<Box<dyn FrameSource>> {
    Err(err(ErrorCode::Unsupported, "este acta-linux se compiló sin capturas para Wayland"))
}

fn status(kind: PermissionName) -> PermissionStatusName {
    let when = |ok: bool, no| if ok { PermissionStatusName::Granted } else { no };
    match kind {
        // Linux no pide permiso para el audio: funciona si hay servidor.
        PermissionName::Microphone | PermissionName::SystemAudio => {
            when(pulse::Query::connect().is_ok(), PermissionStatusName::Denied)
        }
        PermissionName::ScreenRecording if is_wayland() => portal_ready(),
        PermissionName::ScreenRecording => when(x11::Display::open().is_ok(), PermissionStatusName::Denied),
        PermissionName::Accessibility => when(atspi::enabled().unwrap_or(false), PermissionStatusName::NotDetermined),
        PermissionName::Automation => PermissionStatusName::Granted,
    }
}

impl Platform for LinuxPlatform {
    fn name(&self) -> &'static str {
        "acta-linux"
    }

    fn devices(&self) -> PlatformResult<DevicesListResult> {
        pulse::Query::connect().and_then(|mut q| q.devices()).map_err(|e| internal(&e))
    }

    fn audio_processes(&self) -> PlatformResult<Vec<AudioProcess>> {
        pulse::audio_processes().map_err(|e| internal(&e))
    }

    /// En Wayland solo se ven las ventanas de XWayland; de las demás se sabe el
    /// título si la app publica su accesibilidad.
    fn windows(&self, pid: i32) -> Vec<WindowInfo> {
        let found = x11::Display::open().map(|d| d.windows_of(pid)).unwrap_or_default();
        if !found.is_empty() || !is_wayland() {
            return found;
        }
        atspi::titles(pid).into_iter().map(|title| WindowInfo { id: 0, pid, title, width: 0, height: 0 }).collect()
    }

    fn ui_tree(&self, pid: i32) -> Option<Vec<AxNode>> {
        atspi::trees(pid).map_err(|e| eprintln!("acta-linux: AT-SPI: {e:#}")).ok()
    }

    fn open_screen(&self, target: &ScreenTarget) -> PlatformResult<Box<dyn FrameSource>> {
        if is_wayland() {
            // Una app sobre XWayland se captura sola, sin preguntar.
            let display = x11::Display::open().ok();
            return match display.filter(|d| target.pid > 0 && !d.windows_of(target.pid).is_empty()) {
                Some(display) => Ok(Box::new(x11::Capture::new(display, target)?)),
                None => portal_open(),
            };
        }
        let display = x11::Display::open().map_err(|e| err(ErrorCode::Unsupported, format!("{e:#}")))?;
        Ok(Box::new(x11::Capture::new(display, target)?))
    }

    fn permissions(&self) -> Vec<PermissionEntry> {
        [PermissionName::Microphone, PermissionName::SystemAudio, PermissionName::ScreenRecording, PermissionName::Accessibility]
            .into_iter()
            .map(|kind| PermissionEntry { kind, status: status(kind), target: None })
            .collect()
    }

    fn request_permission(&self, kind: PermissionName) -> PlatformResult<PermissionStatusName> {
        match kind {
            PermissionName::Accessibility => atspi::enable().map_err(|e| internal(&e))?,
            // El escritorio pregunta qué pantalla o ventana compartir y acta
            // guarda la respuesta para no volver a preguntar.
            PermissionName::ScreenRecording if is_wayland() => drop(portal_open()?),
            _ => {}
        }
        Ok(status(kind))
    }

    fn profile(&self) -> SystemProfileResult {
        let user = std::env::var("USER").unwrap_or_default();
        let passwd = std::fs::read_to_string("/etc/passwd").unwrap_or_default();
        SystemProfileResult { full_name: full_name(&passwd, &user), preferred_languages: apps::languages() }
    }

    fn installed_apps(&self, icons_dir: &Path, _icon_px: u32) -> PlatformResult<Vec<InstalledAppWire>> {
        apps::installed(icons_dir).map_err(|e| err(ErrorCode::Internal, e.to_string()))
    }

    fn clipboard(&self) -> PlatformResult<Box<dyn ClipboardWatch>> {
        Ok(Box::new(SystemClipboard::new()?))
    }
}

/// Nombre completo de la cuenta: el campo GECOS, hasta la primera coma.
fn full_name(passwd: &str, user: &str) -> Option<String> {
    let line = passwd.lines().find(|l| l.split(':').next() == Some(user))?;
    let name = line.split(':').nth(4)?.split(',').next()?.trim();
    (!name.is_empty()).then(|| name.to_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_full_name_comes_from_the_account() {
        let passwd = "root:x:0:0:root:/root:/bin/sh\nana:x:1000:1000:Ana García,,,:/home/ana:/bin/bash\nx:x:1:1::/:/bin/sh\n";
        assert_eq!(full_name(passwd, "ana").as_deref(), Some("Ana García"));
        assert_eq!(full_name(passwd, "x"), None);
        assert_eq!(full_name(passwd, "nadie"), None);
    }

    /// Teams es Chromium por dentro: se lee una página con sus mismas etiquetas
    /// en un Chrome de verdad, como la lee acta en una reunión.
    #[tokio::test]
    #[ignore = "abre Chrome: lo ejecuta el CI"]
    async fn the_names_of_a_meeting_are_read_from_a_real_browser() {
        use acta_sidecar_kit::teams;
        use std::time::{Duration, Instant};
        // Lo mismo que hace el botón «Conceder» antes de abrir Teams.
        assert_eq!(LinuxPlatform.request_permission(PermissionName::Accessibility).unwrap(), PermissionStatusName::Granted);
        let page = concat!("file:///", env!("CARGO_MANIFEST_DIR"), "/../../scripts/e2e/teams.html").replace('\\', "/").replace("////", "///");
        let profile = std::env::temp_dir().join(format!("acta-teams-{}", std::process::id()));
        let mut chrome = tokio::process::Command::new("google-chrome")
            .arg(format!("--user-data-dir={}", profile.display()))
            .args(["--no-first-run", "--no-default-browser-check", "--no-sandbox", "--window-size=1000,700", &page])
            .kill_on_drop(true)
            .spawn()
            .unwrap();
        let pid = chrome.id().unwrap().cast_signed();
        let end = Instant::now() + Duration::from_secs(60);
        let mut reading = teams::TeamsReading::default();
        while Instant::now() < end && (reading.active.is_empty() || reading.roster.len() < 3) {
            tokio::time::sleep(Duration::from_secs(1)).await;
            reading = teams::read(&LinuxPlatform.ui_tree(pid).unwrap_or_default());
        }
        chrome.kill().await.unwrap();
        println!("{reading:#?}");
        assert!(reading.is_meeting);
        assert_eq!(reading.active, ["Luis Pérez"]);
        assert_eq!(reading.presenter.as_deref(), Some("Ana García"));
        assert_eq!(reading.roster.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(), ["Ana García", "Luis Pérez", "Edu Navajas"]);
        assert!(reading.roster[2].is_self);
    }
}
