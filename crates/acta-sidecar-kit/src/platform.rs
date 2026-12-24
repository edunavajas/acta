//! Lo que cada sistema tiene que saber hacer para el resto del kit.

use crate::ax::AxNode;
use crate::image_ops::Frame;
use crate::wire::{
    AppInfoWire, CalendarEventsArgs, CalendarEventsResult, DevicesListResult, ErrorCode, InstalledAppWire, PermissionEntry,
    PermissionName, PermissionStatusName, ProtocolError, SystemProfileResult,
};
use std::path::Path;

pub type PlatformResult<T> = Result<T, ProtocolError>;

pub fn err(code: ErrorCode, message: impl Into<String>) -> ProtocolError {
    ProtocolError { code, message: message.into() }
}

/// Un proceso que usa el audio ahora mismo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioProcess {
    pub app: AppInfoWire,
    /// Otros nombres por los que se le puede reconocer (ejecutable, nombre del
    /// cliente de audio, ejecutables de los procesos padre).
    pub aliases: Vec<String>,
    pub mic_in_use: bool,
}

/// Ventana visible de un proceso.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowInfo {
    pub id: u64,
    pub pid: i32,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

/// Qué capturar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenTarget {
    /// 0 = grabación manual sin app: la pantalla principal.
    pub pid: i32,
    pub bundle_id: String,
    pub title_hint: Option<String>,
}

/// De dónde salen los fotogramas. `Ok(None)` = todavía no hay ninguno.
pub trait FrameSource: Send {
    fn grab(&mut self) -> PlatformResult<Option<Frame>>;
}

pub trait Platform: Send + Sync + 'static {
    /// Prefijo de los hilos y los mensajes de error.
    fn name(&self) -> &'static str;
    fn devices(&self) -> PlatformResult<DevicesListResult>;
    /// Procesos con audio, con sus PID agrupados por app.
    fn audio_processes(&self) -> PlatformResult<Vec<AudioProcess>>;
    /// Ventanas de una app. Vacío si el sistema no deja verlas (Wayland).
    fn windows(&self, pid: i32) -> Vec<WindowInfo>;
    /// Árbol de accesibilidad por ventana. `None` = no disponible.
    fn ui_tree(&self, pid: i32) -> Option<Vec<AxNode>>;
    fn open_screen(&self, target: &ScreenTarget) -> PlatformResult<Box<dyn FrameSource>>;
    fn permissions(&self) -> Vec<PermissionEntry>;
    fn request_permission(&self, kind: PermissionName) -> PlatformResult<PermissionStatusName>;
    fn profile(&self) -> SystemProfileResult;
    fn installed_apps(&self, icons_dir: &Path, icon_px: u32) -> PlatformResult<Vec<InstalledAppWire>>;
    /// Imagen nueva del portapapeles, o `None` si no ha cambiado.
    fn clipboard(&self) -> PlatformResult<Box<dyn ClipboardWatch>>;
    /// Calendario del sistema. Windows y Linux no ofrecen uno común.
    fn calendar(&self, _args: &CalendarEventsArgs) -> PlatformResult<CalendarEventsResult> {
        Ok(CalendarEventsResult { access: "unsupported".into(), events: vec![] })
    }
}

/// Vigila el portapapeles. Lo copiado antes de crearlo no cuenta.
pub trait ClipboardWatch: Send {
    fn poll(&mut self) -> PlatformResult<Option<Frame>>;
}
