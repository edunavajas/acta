//! Procesos que no pueden sobrevivir a acta en Windows. `kill_on_drop` no llega
//! a actuar si acta se cae o si el instalador la cierra para actualizarla: el
//! modelo se quedaba solo, con 2 GB de memoria y con las DLL de acta cogidas, y
//! la actualización fallaba. Un «job» lo cierra el propio Windows.
#![allow(unsafe_code)]

use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle, RawHandle};
use std::sync::OnceLock;
use windows::Win32::Foundation::HANDLE;
use windows::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOBOBJECT_BASIC_LIMIT_INFORMATION,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation, SetInformationJobObject,
};
use windows::core::{PCWSTR, Result};

/// Un job que cierra sus procesos cuando desaparece su último handle.
fn job() -> Result<OwnedHandle> {
    let limits = JOBOBJECT_EXTENDED_LIMIT_INFORMATION {
        BasicLimitInformation: JOBOBJECT_BASIC_LIMIT_INFORMATION {
            LimitFlags: JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
            ..Default::default()
        },
        ..Default::default()
    };
    // SAFETY: el handle es nuevo y pasa a `OwnedHandle`, que lo cierra una vez;
    // `limits` vive durante la llamada y se pasa con su tamaño.
    unsafe {
        let handle = CreateJobObjectW(None, PCWSTR::null())?;
        let job = OwnedHandle::from_raw_handle(handle.0);
        SetInformationJobObject(
            handle,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        )?;
        Ok(job)
    }
}

fn assign(job: &OwnedHandle, process: RawHandle) -> Result<()> {
    // SAFETY: los dos handles están abiertos mientras dura la llamada.
    unsafe { AssignProcessToJobObject(HANDLE(job.as_raw_handle()), HANDLE(process)) }
}

/// Ata un hijo a la vida de acta. El job dura lo que dura el proceso de acta,
/// acabe como acabe.
pub fn tie(process: RawHandle) {
    static JOB: OnceLock<Option<OwnedHandle>> = OnceLock::new();
    let job = JOB.get_or_init(|| job().inspect_err(|e| tracing::warn!("sin job para los procesos hijo: {e}")).ok());
    if let Some(job) = job
        && let Err(e) = assign(job, process)
    {
        tracing::warn!("el proceso hijo no queda atado a acta: {e}");
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use std::process::Stdio;
    use std::time::Duration;
    use tokio::process::Command;

    #[tokio::test]
    async fn when_acta_dies_its_children_die_too() {
        let mut child = Command::new("ping").args(["-n", "60", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        let job = job().unwrap();
        assign(&job, child.raw_handle().unwrap()).unwrap();
        assert!(child.try_wait().unwrap().is_none(), "sigue vivo mientras viva acta");
        drop(job);
        tokio::time::timeout(Duration::from_secs(10), child.wait()).await.unwrap().unwrap();
    }
}
