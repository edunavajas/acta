//! Grabar va antes que transcribir. La captura por proceso de Windows guarda muy
//! poco audio, se le pida lo que se le pida: con la transcripción en directo a la
//! misma prioridad, el hilo que lo recoge llegaba tarde y se perdía hasta un
//! tercio de la voz de los demás (medido en Windows 11 con 6 núcleos).

#![allow(unsafe_code)]

use windows::Win32::System::Threading::{
    BELOW_NORMAL_PRIORITY_CLASS, GetCurrentProcess, GetCurrentThread, SetPriorityClass, SetThreadPriority,
    THREAD_PRIORITY_TIME_CRITICAL,
};

/// Todo el sidecar cede el paso. Va por proceso porque los hilos los crea
/// onnxruntime y no deja elegir su prioridad.
pub fn yield_to_the_meeting() {
    // SAFETY: el pseudo-identificador del propio proceso siempre es válido.
    if let Err(error) = unsafe { SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS) } {
        eprintln!("acta-win: no se pudo bajar la prioridad: {error}");
    }
}

/// El hilo actual va por delante aunque el proceso ceda. Solo para grabar y
/// entregar el audio: casi no gastan procesador, pero no pueden llegar tarde.
pub fn urgent() {
    // SAFETY: el pseudo-identificador del hilo actual siempre es válido.
    if let Err(error) = unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_TIME_CRITICAL) } {
        eprintln!("acta-win: no se pudo subir la prioridad del audio: {error}");
    }
}
