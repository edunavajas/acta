//! Apps instaladas, sus nombres y sus iconos.
#![allow(unsafe_code)]

use crate::{processes, screen};
use acta_sidecar_kit::image_ops;
use acta_sidecar_kit::wire::InstalledAppWire;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection, DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush,
    SelectObject,
};
use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_SZ, RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{DI_NORMAL, DestroyIcon, DrawIconEx, HICON, PrivateExtractIconsW};
use windows::core::{HSTRING, PWSTR};

const APP_PATHS: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths";
/// La lista de Configuración › Aplicaciones, con la de las apps de 32 bits.
const UNINSTALL: [&str; 2] = [
    r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
    r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
];
/// Apps de reunión que no siempre se apuntan en el registro: variable de la
/// carpeta y ruta dentro de ella.
const USUAL_PLACES: [(&str, &str); 5] = [
    ("APPDATA", r"Zoom\bin\Zoom.exe"),
    ("ProgramFiles", r"Zoom\bin\Zoom.exe"),
    ("ProgramFiles(x86)", r"Zoom\bin\Zoom.exe"),
    ("LOCALAPPDATA", r"slack\slack.exe"),
    ("ProgramFiles", r"Slack\slack.exe"),
];

/// Valor de texto del registro. `name` vacío = valor por defecto de la clave.
pub fn registry_text(root: HKEY, key: &str, name: &str) -> Option<String> {
    let (key, name) = (HSTRING::from(key), HSTRING::from(name));
    let mut buffer = [0u16; 1_024];
    let mut bytes = size_of_val(&buffer) as u32;
    // SAFETY: el tamaño que se pasa es el del búfer propio, en bytes.
    let status =
        unsafe { RegGetValueW(root, &key, &name, RRF_RT_REG_SZ, None, Some(buffer.as_mut_ptr().cast()), Some(&mut bytes)) };
    let len = (bytes as usize / 2).saturating_sub(1);
    (status == ERROR_SUCCESS).then(|| String::from_utf16_lossy(&buffer[..len])).filter(|s| !s.is_empty())
}

fn subkeys(root: HKEY, key: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut handle = HKEY::default();
    // SAFETY: la clave abierta se cierra al salir, y cada nombre se lee en un
    // búfer propio cuya longitud se pasa en `len`.
    unsafe {
        if RegOpenKeyExW(root, &HSTRING::from(key), None, KEY_READ, &mut handle) != ERROR_SUCCESS {
            return out;
        }
        for i in 0.. {
            let mut name = [0u16; 256];
            let mut len = name.len() as u32;
            if RegEnumKeyExW(handle, i, Some(PWSTR(name.as_mut_ptr())), &mut len, None, None, None, None) != ERROR_SUCCESS {
                break;
            }
            out.push(String::from_utf16_lossy(&name[..len as usize]));
        }
        let _ = RegCloseKey(handle);
    }
    out
}

fn process_path(pid: u32) -> Option<PathBuf> {
    // SAFETY: handle propio con permiso mínimo, que se cierra aquí.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut path = [0u16; 1_024];
        let mut len = path.len() as u32;
        let read = QueryFullProcessImageNameW(process, PROCESS_NAME_WIN32, PWSTR(path.as_mut_ptr()), &mut len);
        let _ = CloseHandle(process);
        read.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&path[..len as usize])))
    }
}

/// «Descripción del archivo» del ejecutable: «Google Chrome», «Microsoft Teams».
fn description(path: &Path) -> Option<String> {
    let file = HSTRING::from(path);
    // SAFETY: VerQueryValueW devuelve punteros DENTRO de `data`, que vive hasta
    // el final; la longitud que da se respeta al leer.
    unsafe {
        let size = GetFileVersionInfoSizeW(&file, None);
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        GetFileVersionInfoW(&file, None, size, data.as_mut_ptr().cast()).ok()?;
        let query = |key: &str| {
            let (mut value, mut len) = (std::ptr::null_mut::<core::ffi::c_void>(), 0u32);
            let found = VerQueryValueW(data.as_ptr().cast(), &HSTRING::from(key), &mut value, &mut len).as_bool();
            (found && !value.is_null() && len > 0).then_some((value, len as usize))
        };
        let (translation, len) = query(r"\VarFileInfo\Translation")?;
        if len < 4 {
            return None;
        }
        let words = translation.cast::<u16>();
        let (language, codepage) = (words.read_unaligned(), words.add(1).read_unaligned());
        let (text, len) = query(&format!(r"\StringFileInfo\{language:04x}{codepage:04x}\FileDescription"))?;
        let text = String::from_utf16_lossy(std::slice::from_raw_parts(text.cast::<u16>(), len));
        Some(text.trim_end_matches('\0').trim().to_owned()).filter(|t| !t.is_empty())
    }
}

fn stem(exe: &str) -> String {
    Path::new(exe).file_stem().map_or_else(|| exe.to_owned(), |s| s.to_string_lossy().into_owned())
}

pub fn display_name(pid: u32, exe: &str) -> String {
    process_path(pid).and_then(|p| description(&p)).unwrap_or_else(|| stem(exe))
}

/// Icono del ejecutable en RGBA.
fn icon(path: &Path, px: u32) -> Option<Vec<u8>> {
    let mut file = [0u16; 260];
    let wide: Vec<u16> = path.to_string_lossy().encode_utf16().collect();
    file.get_mut(..wide.len()).filter(|_| wide.len() < 260)?.copy_from_slice(&wide);
    let side = px.cast_signed();
    let header = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: size_of::<BITMAPINFOHEADER>() as u32,
            biWidth: side,
            biHeight: -side,
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..BITMAPINFOHEADER::default()
        },
        ..BITMAPINFO::default()
    };
    // SAFETY: icono, contexto y mapa de bits son propios y se liberan aquí. El
    // mapa tiene `px * px * 4` bytes y se copia antes de borrarlo.
    unsafe {
        let mut icons = [HICON::default()];
        let found = PrivateExtractIconsW(&file, 0, side, side, Some(&mut icons), None, 0);
        if found == 0 || found == u32::MAX || icons[0].is_invalid() {
            return None;
        }
        let dc = CreateCompatibleDC(None);
        let mut bits = std::ptr::null_mut();
        let bitmap = CreateDIBSection(Some(dc), &header, DIB_RGB_COLORS, &mut bits, None, 0);
        let mut rgba = None;
        if let Ok(bitmap) = bitmap {
            let previous = SelectObject(dc, bitmap.into());
            if DrawIconEx(dc, 0, 0, icons[0], side, side, 0, None, DI_NORMAL).is_ok() {
                let _ = GdiFlush();
                let mut data = std::slice::from_raw_parts(bits.cast::<u8>(), (px * px * 4) as usize).to_vec();
                data.as_chunks_mut::<4>().0.iter_mut().for_each(|p| p.swap(0, 2));
                rgba = Some(data);
            }
            SelectObject(dc, previous);
            let _ = DeleteObject(bitmap.into());
        }
        let _ = DeleteDC(dc);
        let _ = DestroyIcon(icons[0]);
        rgba
    }
}

/// Ejecutable del icono con el que una app sale en la lista de instaladas:
/// `"C:\…\Zoom.exe",0`. Los desinstaladores y los `.ico` no dicen cuál es.
fn icon_exe(display_icon: &str) -> Option<PathBuf> {
    let (path, _) = display_icon.rsplit_once(',').filter(|(_, n)| n.trim().parse::<i32>().is_ok()).unwrap_or((display_icon, ""));
    let path = PathBuf::from(path.trim().trim_matches('"'));
    let name = path.file_name()?.to_string_lossy().to_lowercase();
    let helper = ["unins", "setup", "install", "update"].iter().any(|w| name.contains(w));
    (name.ends_with(".exe") && !helper).then_some(path)
}

/// Ejecutables conocidos: los del registro («App Paths»), los de la lista de
/// apps instaladas (Zoom se instala por usuario y solo está ahí), los alias de
/// las apps de la tienda (`ms-teams.exe`) y los que tienen una ventana abierta.
pub fn installed(icons_dir: &Path, icon_px: u32) -> std::io::Result<Vec<InstalledAppWire>> {
    std::fs::create_dir_all(icons_dir)?;
    let mut found: BTreeMap<String, PathBuf> = BTreeMap::new();
    for root in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
        for exe in subkeys(root, APP_PATHS) {
            if let Some(path) = registry_text(root, &format!(r"{APP_PATHS}\{exe}"), "") {
                found.insert(exe.to_lowercase(), PathBuf::from(path.trim_matches('"')));
            }
        }
    }
    let mut add = |path: PathBuf| {
        if let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase()).filter(|_| path.is_file()) {
            found.entry(name).or_insert(path);
        }
    };
    for (root, list) in [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().flat_map(|r| UNINSTALL.map(|u| (r, u))) {
        let icons = subkeys(root, list).into_iter().filter_map(|app| registry_text(root, &format!(r"{list}\{app}"), "DisplayIcon"));
        icons.filter_map(|i| icon_exe(&i)).for_each(&mut add);
    }
    for (dir, file) in USUAL_PLACES {
        if let Some(dir) = std::env::var_os(dir) {
            add(PathBuf::from(dir).join(file));
        }
    }
    let aliases = std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(r"Microsoft\WindowsApps"));
    for entry in aliases.and_then(|d| std::fs::read_dir(d).ok()).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().to_lowercase();
        if name.ends_with(".exe") {
            found.entry(name).or_insert_with(|| entry.path());
        }
    }
    let processes = processes::snapshot();
    let mut running = BTreeSet::new();
    for pid in screen::windowed_pids() {
        let root = processes.root(pid);
        if let Some(path) = process_path(root)
            && let Some(name) = path.file_name().map(|n| n.to_string_lossy().to_lowercase())
        {
            running.insert(name.clone());
            found.insert(name, path);
        }
    }
    Ok(found
        .into_iter()
        .filter(|(exe, _)| exe.ends_with(".exe"))
        .map(|(exe, path)| {
            let png = icons_dir.join(format!("{exe}.png"));
            let ready = png.is_file()
                || icon(&path, icon_px).is_some_and(|rgba| image_ops::write_png(&png, icon_px, icon_px, &rgba).is_ok());
            InstalledAppWire {
                name: description(&path).unwrap_or_else(|| stem(&exe)),
                running: running.contains(&exe),
                path: path.to_string_lossy().into_owned(),
                icon_path: ready.then(|| png.to_string_lossy().into_owned()),
                bundle_id: exe,
            }
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_system_program_has_name_and_icon() {
        let path = PathBuf::from(r"C:\Windows\explorer.exe");
        assert!(description(&path).is_some());
        let rgba = icon(&path, 32).unwrap();
        assert!(rgba.iter().any(|b| *b != 0));
        assert!(process_path(std::process::id()).unwrap().to_string_lossy().ends_with(".exe"));
    }

    #[test]
    fn the_icon_of_an_installed_app_tells_its_executable() {
        let exe = |s: &str| icon_exe(s).map(|p| p.to_string_lossy().into_owned());
        let zoom = r"C:\Users\José Pérez\AppData\Roaming\Zoom\bin\Zoom.exe";
        assert_eq!(exe(zoom).as_deref(), Some(zoom));
        assert_eq!(exe(&format!("\"{zoom}\",0")).as_deref(), Some(zoom));
        assert_eq!(exe(&format!("{zoom},-101")).as_deref(), Some(zoom));
        assert_eq!(exe(r"C:\Users\ana\AppData\Local\slack\app.ico"), None);
        assert_eq!(exe(r"C:\Program Files\Cosa\unins000.exe"), None);
        assert_eq!(exe(r"C:\Users\ana\AppData\Local\Microsoft\OneDrive\26\OneDriveSetup.exe,-101"), None);
    }

    #[test]
    fn installed_apps_have_an_executable_and_do_not_repeat() {
        let dir = std::env::temp_dir().join(format!("acta-iconos-{}", std::process::id()));
        let apps = installed(&dir, 32).unwrap();
        let ids: BTreeSet<&str> = apps.iter().map(|a| a.bundle_id.as_str()).collect();
        assert_eq!(ids.len(), apps.len());
        assert!(apps.iter().any(|a| a.icon_path.is_some()));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
