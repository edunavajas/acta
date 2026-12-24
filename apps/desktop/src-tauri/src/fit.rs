//! La ventana principal en pantallas pequeñas. Windows la abre con el tamaño de
//! `tauri.conf.json` aunque no quepa: en un portátil de 1080p al 150 % la barra de
//! tareas tapaba los botones de abajo. macOS la ajusta solo.

/// Aire que se deja alrededor al restaurar la ventana, en píxeles.
const MARGIN: u32 = 48;

/// Tamaño interior que sí cabe en el área de trabajo, o `None` si ya cabe.
/// Todo en píxeles físicos; `frame` es lo que añaden el marco y el título.
fn inner_that_fits(inner: (u32, u32), frame: (u32, u32), work: (u32, u32)) -> Option<(u32, u32)> {
    if inner.0 + frame.0 <= work.0 && inner.1 + frame.1 <= work.1 {
        return None;
    }
    let side = |inner: u32, frame: u32, work: u32| inner.min(work.saturating_sub(frame + MARGIN));
    Some((side(inner.0, frame.0, work.0), side(inner.1, frame.1, work.1)))
}

/// Si no cabe, se abre maximizada; al restaurarla queda centrada y entera.
#[cfg(windows)]
pub fn install(app: &tauri::AppHandle) {
    use tauri::Manager;
    let Some(win) = app.get_webview_window("main") else { return };
    let resize = || -> tauri::Result<()> {
        let Some(monitor) = win.current_monitor()? else { return Ok(()) };
        let (inner, outer, work) = (win.inner_size()?, win.outer_size()?, monitor.work_area().size);
        let frame = (outer.width.saturating_sub(inner.width), outer.height.saturating_sub(inner.height));
        if let Some((w, h)) = inner_that_fits((inner.width, inner.height), frame, (work.width, work.height)) {
            // El mínimo de `tauri.conf.json` tampoco tiene por qué caber.
            win.set_min_size(None::<tauri::Size>)?;
            win.set_size(tauri::PhysicalSize::new(w, h))?;
            win.center()?;
            win.maximize()?;
        }
        Ok(())
    };
    if let Err(e) = resize() {
        tracing::warn!("no se pudo ajustar la ventana a la pantalla: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_window_taller_than_the_work_area_is_shrunk_and_the_rest_is_untouched() {
        let frame = (16, 39);
        assert_eq!(inner_that_fits((1200, 800), frame, (1920, 1032)), None);
        // 1280x800 con la barra de tareas: cabe a lo ancho, no a lo alto.
        assert_eq!(inner_that_fits((1200, 800), frame, (1280, 752)), Some((1200, 665)));
        // 1080p al 150 %: 1800x1200 píxeles pedidos.
        assert_eq!(inner_that_fits((1800, 1200), frame, (1920, 1008)), Some((1800, 921)));
        // Pantalla diminuta: nunca un tamaño negativo.
        assert_eq!(inner_that_fits((1200, 800), frame, (40, 40)), Some((0, 0)));
    }
}
