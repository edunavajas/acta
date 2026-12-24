//! Ventanas y fotogramas con GDI. La ventana se pide a la propia app
//! (`PrintWindow`), así sale entera aunque otra la tape. Lo que se marca como
//! protegido (el panel flotante de acta) no sale.
#![allow(unsafe_code)]

use crate::processes;
use acta_sidecar_kit::image_ops::{Frame, PixelOrder};
use acta_sidecar_kit::platform::{FrameSource, PlatformResult, ScreenTarget, WindowInfo, err};
use acta_sidecar_kit::wire::ErrorCode;
use windows::Win32::Foundation::{HWND, LPARAM, RECT};
use windows::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, DIB_RGB_COLORS, DeleteDC, DeleteObject,
    GetDC, GetDIBits, HBITMAP, HDC, ReleaseDC, SRCCOPY, SelectObject,
};
use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GW_OWNER, GetSystemMetrics, GetWindow, GetWindowRect, GetWindowTextW, GetWindowThreadProcessId, IsIconic,
    IsWindowVisible, SM_CXSCREEN, SM_CYSCREEN,
};
use windows::core::BOOL;

/// PW_RENDERFULLCONTENT: incluye lo que pinta la GPU (Teams, navegadores).
const RENDER_FULL: PRINT_WINDOW_FLAGS = PRINT_WINDOW_FLAGS(2);
/// Más pequeño que esto no es la ventana de una app.
const MIN_SIDE: u32 = 120;

unsafe extern "system" fn collect(window: HWND, list: LPARAM) -> BOOL {
    // SAFETY: `list` es el Vec que pasa `all_windows`, vivo durante EnumWindows.
    unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
    true.into()
}

fn all_windows() -> Vec<HWND> {
    let mut out: Vec<HWND> = Vec::new();
    // SAFETY: el callback solo escribe en `out`, que vive hasta el retorno.
    let _ = unsafe { EnumWindows(Some(collect), LPARAM(std::ptr::from_mut(&mut out) as isize)) };
    out
}

fn info(window: HWND) -> Option<WindowInfo> {
    // SAFETY: consultas de una ventana; si ya no existe devuelven cero o error.
    unsafe {
        if !IsWindowVisible(window).as_bool() || GetWindow(window, GW_OWNER).is_ok_and(|o| !o.is_invalid()) {
            return None;
        }
        // Ventanas «encapotadas»: UWP suspendidas o en otro escritorio virtual.
        let mut cloaked = 0u32;
        let _ = DwmGetWindowAttribute(window, DWMWA_CLOAKED, std::ptr::from_mut(&mut cloaked).cast(), size_of::<u32>() as u32);
        let mut rect = RECT::default();
        GetWindowRect(window, &mut rect).ok()?;
        let (width, height) = ((rect.right - rect.left).max(0).cast_unsigned(), (rect.bottom - rect.top).max(0).cast_unsigned());
        let minimized = IsIconic(window).as_bool();
        if cloaked != 0 || (!minimized && (width < MIN_SIDE || height < MIN_SIDE)) {
            return None;
        }
        let mut pid = 0;
        GetWindowThreadProcessId(window, Some(&mut pid));
        let mut title = [0u16; 512];
        let len = usize::try_from(GetWindowTextW(window, &mut title)).unwrap_or(0);
        Some(WindowInfo {
            id: window.0 as u64,
            pid: pid.cast_signed(),
            title: String::from_utf16_lossy(&title[..len]),
            width: if minimized { 0 } else { width },
            height: if minimized { 0 } else { height },
        })
    }
}

/// Ventanas visibles de la app de `pid`, estén en el proceso que estén.
pub fn windows_of(pid: i32) -> Vec<WindowInfo> {
    let processes = processes::snapshot();
    let root = processes.root(pid.cast_unsigned());
    all_windows().into_iter().filter_map(info).filter(|w| processes.root(w.pid.cast_unsigned()) == root).collect()
}

/// PID de todas las ventanas visibles con título.
pub fn windowed_pids() -> Vec<u32> {
    all_windows().into_iter().filter_map(info).filter(|w| !w.title.is_empty()).map(|w| w.pid.cast_unsigned()).collect()
}

pub fn handle(w: &WindowInfo) -> HWND {
    HWND(w.id as *mut core::ffi::c_void)
}

/// La ventana de la reunión: la del título pedido o, si no, la más grande.
fn choose(windows: Vec<WindowInfo>, hint: Option<&str>) -> Option<WindowInfo> {
    let hint = hint.map(str::to_lowercase).filter(|h| !h.is_empty());
    let hinted = |w: &WindowInfo| hint.as_ref().is_some_and(|h| w.title.to_lowercase().contains(h.as_str()));
    windows.into_iter().filter(|w| w.width > 0).max_by_key(|w| (hinted(w), u64::from(w.width) * u64::from(w.height)))
}

/// Pinta en un mapa de bits en memoria y lo copia.
fn draw(width: i32, height: i32, paint: impl FnOnce(HDC, HDC) -> bool) -> Option<Frame> {
    // SAFETY: todo lo que se crea aquí se libera aquí, en orden inverso, y
    // GetDIBits escribe en un búfer del tamaño exacto que describe la cabecera.
    unsafe {
        let screen = GetDC(None);
        let memory = CreateCompatibleDC(Some(screen));
        let bitmap: HBITMAP = CreateCompatibleBitmap(screen, width, height);
        let previous = SelectObject(memory, bitmap.into());
        let painted = paint(memory, screen);
        SelectObject(memory, previous);
        let mut pixels = vec![0u8; usize::try_from(width * height * 4).unwrap_or(0)];
        let mut header = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                // Negativo: filas de arriba abajo.
                biHeight: -height,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..BITMAPINFOHEADER::default()
            },
            ..BITMAPINFO::default()
        };
        let rows = if painted {
            GetDIBits(memory, bitmap, 0, height.cast_unsigned(), Some(pixels.as_mut_ptr().cast()), &mut header, DIB_RGB_COLORS)
        } else {
            0
        };
        let _ = DeleteObject(bitmap.into());
        let _ = DeleteDC(memory);
        ReleaseDC(None, screen);
        if rows != height {
            return None;
        }
        Frame::from_pixels(width.cast_unsigned(), height.cast_unsigned(), width as usize * 4, PixelOrder::Bgrx, &pixels)
    }
}

struct Capture {
    target: ScreenTarget,
}

impl FrameSource for Capture {
    fn grab(&mut self) -> PlatformResult<Option<Frame>> {
        if self.target.pid <= 0 {
            // SAFETY: consulta del tamaño de la pantalla principal.
            let (w, h) = unsafe { (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN)) };
            // SAFETY: los dos contextos viven durante la llamada a `draw`.
            let frame = draw(w, h, |to, screen| unsafe { BitBlt(to, 0, 0, w, h, Some(screen), 0, 0, SRCCOPY).is_ok() });
            return frame.map(Some).ok_or_else(|| err(ErrorCode::Internal, "Windows no dejó copiar la pantalla"));
        }
        // Se busca cada vez: Teams abre otra ventana al compartir o al minimizar.
        let Some(window) = choose(windows_of(self.target.pid), self.target.title_hint.as_deref()) else { return Ok(None) };
        let (w, h) = (window.width.cast_signed(), window.height.cast_signed());
        // SAFETY: PrintWindow admite un HWND que ya no exista (devuelve falso).
        Ok(draw(w, h, |to, _| unsafe { PrintWindow(handle(&window), to, RENDER_FULL).as_bool() }).filter(|f| !f.is_blank()))
    }
}

pub fn open(target: &ScreenTarget) -> Box<dyn FrameSource> {
    Box::new(Capture { target: target.clone() })
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_hinted_window_wins_over_the_biggest() {
        let w = |id, title: &str, side| WindowInfo { id, pid: 1, title: title.into(), width: side, height: side };
        let all = vec![w(1, "Chat", 900), w(2, "Reunión semanal | Teams", 300), w(3, "Oculta", 0)];
        assert_eq!(choose(all.clone(), Some("reunión semanal")).unwrap().id, 2);
        assert_eq!(choose(all, None).unwrap().id, 1);
        assert!(choose(vec![], None).is_none());
    }

    #[test]
    fn the_whole_screen_can_be_captured() {
        let target = ScreenTarget { pid: 0, bundle_id: String::new(), title_hint: None };
        let frame = open(&target).grab().unwrap().unwrap();
        assert!(frame.width > 100 && frame.rgb.len() == (frame.width * frame.height * 3) as usize);
    }
}
