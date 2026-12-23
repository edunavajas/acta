//! Dispositivos de audio y apps que usan el micrófono ahora mismo.
#![allow(unsafe_code)]

use crate::apps;
use crate::capture::init_com;
use crate::processes;
use acta_sidecar_kit::platform::{AudioProcess, PlatformResult, err};
use acta_sidecar_kit::wire::{AppInfoWire, DeviceWire, DevicesListResult, ErrorCode};
use anyhow::Result;
use std::collections::BTreeMap;
use windows::Win32::Devices::FunctionDiscovery::PKEY_Device_FriendlyName;
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::Media::Audio::{
    AudioSessionStateActive, DEVICE_STATE_ACTIVE, EDataFlow, IAudioSessionControl2, IAudioSessionManager2, IMMDevice,
    IMMDeviceEnumerator, MMDeviceEnumerator, eCapture, eConsole, eRender,
};
use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance, CoTaskMemFree, STGM_READ};
use windows::core::Interface;

/// PKEY_Device_EnumeratorName: el bus del que cuelga (USB, BTHENUM, HDAUDIO…).
const PKEY_ENUMERATOR: PROPERTYKEY =
    PROPERTYKEY { fmtid: windows::core::GUID::from_u128(0xa45c254e_df1c_4efd_8020_67d146a850e0), pid: 24 };

pub fn enumerator() -> Result<IMMDeviceEnumerator> {
    // SAFETY: COM ya está iniciado en este hilo (`init_com`).
    Ok(unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL)? })
}

pub fn device_id(device: &IMMDevice) -> Result<String> {
    // SAFETY: GetId reserva la cadena; se copia y se libera aquí mismo.
    unsafe {
        let id = device.GetId()?;
        let text = id.to_string();
        CoTaskMemFree(Some(id.0.cast()));
        Ok(text?)
    }
}

fn property(device: &IMMDevice, key: &PROPERTYKEY) -> String {
    // SAFETY: lectura de una propiedad del dispositivo; el PROPVARIANT es
    // propio y se limpia al soltarlo.
    unsafe { device.OpenPropertyStore(STGM_READ).and_then(|s| s.GetValue(key)) }.map(|v| v.to_string()).unwrap_or_default()
}

pub fn device_name(device: &IMMDevice) -> String {
    property(device, &PKEY_Device_FriendlyName)
}

/// Dispositivo predeterminado de entrada o salida.
pub fn default_device(flow: EDataFlow) -> Result<IMMDevice> {
    // SAFETY: consulta COM sin punteros propios.
    Ok(unsafe { enumerator()?.GetDefaultAudioEndpoint(flow, eConsole)? })
}

fn transport(bus: &str) -> &'static str {
    let bus = bus.to_uppercase();
    match bus.as_str() {
        "USB" => "usb",
        b if b.starts_with("BTH") => "bluetooth",
        "HDAUDIO" | "INTELAUDIO" | "SOUNDWIRE" => "builtin",
        "ROOT" | "SWD" => "virtual",
        _ => "other",
    }
}

fn list_flow(flow: EDataFlow) -> Result<Vec<DeviceWire>> {
    let default = default_device(flow).and_then(|d| device_id(&d)).unwrap_or_default();
    let mut out = Vec::new();
    // SAFETY: recorrido COM por índices dentro de GetCount.
    unsafe {
        let all = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            let device = all.Item(i)?;
            let uid = device_id(&device)?;
            out.push(DeviceWire {
                name: device_name(&device),
                is_default: uid == default,
                transport: transport(&property(&device, &PKEY_ENUMERATOR)).into(),
                uid,
            });
        }
    }
    Ok(out)
}

pub fn list() -> PlatformResult<DevicesListResult> {
    let read = || -> Result<DevicesListResult> {
        let _com = init_com()?;
        Ok(DevicesListResult { inputs: list_flow(eCapture)?, outputs: list_flow(eRender)? })
    };
    read().map_err(|e| err(ErrorCode::Internal, format!("dispositivos de audio: {e:#}")))
}

/// PID con una sesión de audio en algún dispositivo de `flow`.
fn session_pids(flow: EDataFlow, only_active: bool) -> Result<Vec<u32>> {
    let mut out = Vec::new();
    // SAFETY: recorrido COM por índices dentro de los contadores devueltos.
    unsafe {
        let all = enumerator()?.EnumAudioEndpoints(flow, DEVICE_STATE_ACTIVE)?;
        for i in 0..all.GetCount()? {
            let Ok(manager) = all.Item(i)?.Activate::<IAudioSessionManager2>(CLSCTX_ALL, None) else { continue };
            let sessions = manager.GetSessionEnumerator()?;
            for s in 0..sessions.GetCount()? {
                let Ok(control) = sessions.GetSession(s) else { continue };
                if only_active && control.GetState()? != AudioSessionStateActive {
                    continue;
                }
                let control: IAudioSessionControl2 = control.cast()?;
                // Con varios procesos devuelve AUDCLNT_S_NO_SINGLE_PROCESS y el
                // PID del primero: sirve igual.
                if let Ok(pid) = control.GetProcessId()
                    && pid != 0
                {
                    out.push(pid);
                }
            }
        }
    }
    Ok(out)
}

pub fn audio_processes() -> PlatformResult<Vec<AudioProcess>> {
    let read = || -> Result<Vec<AudioProcess>> {
        let _com = init_com()?;
        let processes = processes::snapshot();
        let mic = session_pids(eCapture, true)?;
        let mut apps: BTreeMap<u32, AudioProcess> = BTreeMap::new();
        for (pid, mic_in_use) in
            mic.into_iter().map(|p| (p, true)).chain(session_pids(eRender, false)?.into_iter().map(|p| (p, false)))
        {
            // Lo que graba la propia acta no cuenta como reunión.
            if pid == std::process::id() {
                continue;
            }
            let root = processes.root(pid);
            let Some(exe) = processes.exe(root) else { continue };
            let app = apps.entry(root).or_insert_with(|| AudioProcess {
                app: AppInfoWire {
                    pid: root.cast_signed(),
                    bundle_id: exe.to_lowercase(),
                    name: apps::display_name(root, exe),
                    audio_pids: vec![],
                },
                aliases: vec![],
                mic_in_use: false,
            });
            app.mic_in_use |= mic_in_use;
            if !app.app.audio_pids.contains(&pid.cast_signed()) {
                app.app.audio_pids.push(pid.cast_signed());
            }
            if let Some(alias) = processes.exe(pid).map(str::to_lowercase)
                && !app.aliases.contains(&alias)
            {
                app.aliases.push(alias);
            }
        }
        Ok(apps.into_values().collect())
    };
    read().map_err(|e| err(ErrorCode::Internal, format!("sesiones de audio: {e:#}")))
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_bus_says_what_kind_of_device_it_is() {
        assert_eq!(["USB", "BTHHFENUM", "HDAUDIO", "ROOT", "?"].map(transport), ["usb", "bluetooth", "builtin", "virtual", "other"]);
    }

    #[test]
    fn listing_real_devices_and_sessions_never_fails() {
        let d = list().unwrap();
        assert!(d.inputs.iter().filter(|d| d.is_default).count() <= 1);
        assert!(d.inputs.iter().chain(&d.outputs).all(|d| !d.uid.is_empty() && !d.name.is_empty()));
        audio_processes().unwrap();
    }
}
