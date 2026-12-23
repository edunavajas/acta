//! [`Platform`] de Windows.
#![allow(unsafe_code)]

use crate::{apps, devices, screen, uia};
use acta_sidecar_kit::ax::AxNode;
use acta_sidecar_kit::clipboard_image::SystemClipboard;
use acta_sidecar_kit::image_ops::Frame;
use acta_sidecar_kit::platform::{
    AudioProcess, ClipboardWatch, FrameSource, Platform, PlatformResult, ScreenTarget, WindowInfo, err,
};
use acta_sidecar_kit::wire::{
    DevicesListResult, ErrorCode, InstalledAppWire, PermissionEntry, PermissionName, PermissionStatusName, SystemProfileResult,
};
use std::path::Path;
use windows::Win32::Globalization::{GetUserPreferredUILanguages, MUI_LANGUAGE_NAME};
use windows::Win32::Security::Authentication::Identity::{GetUserNameExW, NameDisplay};
use windows::Win32::System::DataExchange::GetClipboardSequenceNumber;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
use windows::Win32::UI::HiDpi::{DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext};
use windows::core::PWSTR;

const MIC_CONSENT: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\CapabilityAccessManager\ConsentStore\microphone";

/// Sin esto Windows da las medidas escaladas y las capturas salen recortadas.
pub fn use_physical_pixels() {
    // SAFETY: ajuste del propio proceso, antes de crear ventanas.
    if let Err(e) = unsafe { SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) } {
        eprintln!("acta-win: sin medidas reales de pantalla: {e}");
    }
}

/// Privacidad → Micrófono. Se bloquea para todo el equipo, para la cuenta o
/// para las apps de escritorio; basta con uno.
fn microphone() -> PermissionStatusName {
    let non_packaged = format!(r"{MIC_CONSENT}\NonPackaged");
    let denied = [(HKEY_LOCAL_MACHINE, MIC_CONSENT), (HKEY_CURRENT_USER, MIC_CONSENT), (HKEY_CURRENT_USER, &non_packaged)]
        .into_iter()
        .any(|(root, key)| apps::registry_text(root, key, "Value").is_some_and(|v| v.eq_ignore_ascii_case("deny")));
    if denied { PermissionStatusName::Denied } else { PermissionStatusName::Granted }
}

fn status(kind: PermissionName) -> PermissionStatusName {
    // Windows solo restringe el micrófono; el resto no tiene permiso que pedir.
    if kind == PermissionName::Microphone { microphone() } else { PermissionStatusName::Granted }
}

pub struct WinPlatform;

impl Platform for WinPlatform {
    fn name(&self) -> &'static str {
        "acta-win"
    }

    fn devices(&self) -> PlatformResult<DevicesListResult> {
        devices::list()
    }

    fn audio_processes(&self) -> PlatformResult<Vec<AudioProcess>> {
        devices::audio_processes()
    }

    fn windows(&self, pid: i32) -> Vec<WindowInfo> {
        screen::windows_of(pid)
    }

    fn ui_tree(&self, pid: i32) -> Option<Vec<AxNode>> {
        let handles: Vec<_> = screen::windows_of(pid).iter().map(screen::handle).collect();
        uia::trees(&handles).map_err(|e| eprintln!("acta-win: UI Automation: {e:#}")).ok()
    }

    fn open_screen(&self, target: &ScreenTarget) -> PlatformResult<Box<dyn FrameSource>> {
        Ok(screen::open(target))
    }

    fn permissions(&self) -> Vec<PermissionEntry> {
        [PermissionName::Microphone, PermissionName::SystemAudio, PermissionName::ScreenRecording, PermissionName::Accessibility]
            .into_iter()
            .map(|kind| PermissionEntry { kind, status: status(kind), target: None })
            .collect()
    }

    /// Windows no deja pedir el micrófono desde una app de escritorio: se
    /// devuelve cómo está, y la app abre la página de Privacidad.
    fn request_permission(&self, kind: PermissionName) -> PlatformResult<PermissionStatusName> {
        Ok(status(kind))
    }

    fn profile(&self) -> SystemProfileResult {
        let mut name = [0u16; 256];
        let mut len = name.len() as u32;
        // SAFETY: `len` lleva el tamaño del búfer y vuelve con lo escrito.
        let full_name = unsafe { GetUserNameExW(NameDisplay, Some(PWSTR(name.as_mut_ptr())), &mut len) }
            .then(|| String::from_utf16_lossy(&name[..len as usize]))
            .filter(|n| !n.trim().is_empty());
        let (mut count, mut size) = (0u32, 1_024u32);
        let mut languages = [0u16; 1_024];
        // SAFETY: igual que arriba; la lista viene separada por ceros.
        let read = unsafe {
            GetUserPreferredUILanguages(MUI_LANGUAGE_NAME, &mut count, Some(PWSTR(languages.as_mut_ptr())), &mut size)
        };
        let preferred_languages = read
            .map(|()| languages[..size as usize].split(|c| *c == 0).filter(|l| !l.is_empty()).map(String::from_utf16_lossy).collect())
            .unwrap_or_default();
        SystemProfileResult { full_name, preferred_languages }
    }

    fn installed_apps(&self, icons_dir: &Path, icon_px: u32) -> PlatformResult<Vec<InstalledAppWire>> {
        apps::installed(icons_dir, icon_px).map_err(|e| err(ErrorCode::Internal, e.to_string()))
    }

    fn clipboard(&self) -> PlatformResult<Box<dyn ClipboardWatch>> {
        Ok(Box::new(Clipboard { sequence: sequence(), inner: SystemClipboard::new()? }))
    }
}

fn sequence() -> u32 {
    // SAFETY: lee un contador del sistema.
    unsafe { GetClipboardSequenceNumber() }
}

/// El contador del sistema dice si algo ha cambiado sin abrir el portapapeles.
struct Clipboard {
    sequence: u32,
    inner: SystemClipboard,
}

impl ClipboardWatch for Clipboard {
    fn poll(&mut self) -> PlatformResult<Option<Frame>> {
        let now = sequence();
        if std::mem::replace(&mut self.sequence, now) == now {
            return Ok(None);
        }
        self.inner.poll()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_microphone_can_be_denied() {
        let all = WinPlatform.permissions();
        assert_eq!(all.len(), 4);
        assert!(all.iter().all(|p| p.kind == PermissionName::Microphone || p.status == PermissionStatusName::Granted));
    }

    #[test]
    fn the_profile_says_the_language() {
        assert!(WinPlatform.profile().preferred_languages.iter().all(|l| l.len() >= 2));
    }

    #[test]
    fn the_accessibility_tree_of_a_process_without_windows_is_empty() {
        assert_eq!(WinPlatform.ui_tree(std::process::id().cast_signed()), Some(vec![]));
    }

    /// Teams es Chromium por dentro: se lee una página con sus mismas etiquetas
    /// en un Chrome de verdad, como la lee acta en una reunión.
    #[tokio::test]
    #[ignore = "abre Chrome: lo ejecuta el CI"]
    async fn the_names_of_a_meeting_are_read_from_a_real_browser() {
        use acta_sidecar_kit::teams;
        use std::time::{Duration, Instant};
        let page = concat!("file:///", env!("CARGO_MANIFEST_DIR"), "/../../scripts/e2e/teams.html").replace('\\', "/").replace("////", "///");
        let profile = std::env::temp_dir().join(format!("acta-teams-{}", std::process::id()));
        let mut chrome = tokio::process::Command::new(r"C:\Program Files\Google\Chrome\Application\chrome.exe")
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
            reading = teams::read(&WinPlatform.ui_tree(pid).unwrap_or_default());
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
