//! Captura WASAPI. Las llamadas a Windows quedan aquí, con su contrato de
//! seguridad junto a cada uso. Cada pista emite PCM mono a 16 kHz.

#![allow(unsafe_code)]

use std::mem::ManuallyDrop;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::SyncSender;
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

use crate::{devices, processes};
use acta_sidecar_kit::{matching, protocol::ErrorCode};
use anyhow::{Context, Result, bail};
use windows::Wdk::System::SystemServices::RtlGetVersion;
use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Media::Audio::{
    AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY, AUDCLNT_BUFFERFLAGS_SILENT,
    ActivateAudioInterfaceAsync,
    AUDIOCLIENT_ACTIVATION_PARAMS, AUDIOCLIENT_ACTIVATION_PARAMS_0,
    AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK, AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS,
    AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM,
    AUDCLNT_STREAMFLAGS_LOOPBACK, AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
    IActivateAudioInterfaceAsyncOperation,
    IActivateAudioInterfaceCompletionHandler, IActivateAudioInterfaceCompletionHandler_Impl,
    IAudioCaptureClient, IAudioClient,
    EDataFlow, PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
    VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK, WAVEFORMATEX, WAVEFORMATEXTENSIBLE,
    WAVEFORMATEXTENSIBLE_0, eCapture, eRender,
};
use windows::Win32::Media::KernelStreaming::{KSDATAFORMAT_SUBTYPE_PCM, WAVE_FORMAT_EXTENSIBLE};
use windows::Win32::System::Com::{
    BLOB, CLSCTX_ALL, COINIT_MULTITHREADED, CoInitializeEx, CoUninitialize,
    CoTaskMemFree,
};
use windows::Win32::System::Com::StructuredStorage::PROPVARIANT;
use windows::Win32::System::SystemInformation::OSVERSIONINFOW;
use windows::Win32::System::Variant::VT_BLOB;
use windows::core::{Interface, IUnknown, Ref, implement};
/// mmreg.h: WAVE_FORMAT_IEEE_FLOAT = 3 (evita activar Win32_Media_Multimedia).
const WAVE_FORMAT_IEEE_FLOAT: u16 = 3;
const WAVE_FORMAT_PCM: u16 = 1;
/// ksmedia.h: KSDATAFORMAT_SUBTYPE_IEEE_FLOAT (evita activar Win32_Media_Multimedia).
const KSDATAFORMAT_SUBTYPE_IEEE_FLOAT: windows::core::GUID =
    windows::core::GUID::from_u128(0x0000_0003_0000_0010_8000_00aa_0038_9b71);

use acta_sidecar_kit::assemble::OUTPUT_SAMPLE_RATE;
use acta_sidecar_kit::protocol::{CaptureStartArgs, Outgoing, TrackName};
use acta_sidecar_kit::resample::Resampler;
use acta_sidecar_kit::session::{LaunchError, SpawnedTracks, TrackControls, TrackLauncher};
use acta_sidecar_kit::track::{SilenceClock, TrackIo, stop_tracks, track_label};

#[derive(Debug, Clone, PartialEq, Eq)]
enum Source {
    /// Micrófono elegido por su identificador, o el predeterminado.
    Mic { uid: Option<String> },
    /// Todo lo que se reproduce en la salida por defecto.
    RenderLoopback,
    /// Lo que reproduce el proceso indicado y sus procesos hijos.
    ProcessLoopback { pid: u32 },
}

/// Versión real del SO (major.minor.build): sin manifiesto, `GetVersionExW`
/// miente y devolvería 6.2. El contenido alimenta el campo `macos_version`
/// del `hello`; el nombre del campo lo fija el contrato del cliente.
fn windows_version() -> String {
    let mut info = OSVERSIONINFOW {
        dwOSVersionInfoSize: std::mem::size_of::<OSVERSIONINFOW>() as u32,
        ..OSVERSIONINFOW::default()
    };
    // SAFETY: llamada de ntdll con un struct de salida propio inicializado;
    // no toca memoria ajena y solo escribe en `info`.
    let status = unsafe { RtlGetVersion(&mut info) };
    if status.0 >= 0 {
        format!("{}.{}.{}", info.dwMajorVersion, info.dwMinorVersion, info.dwBuildNumber)
    } else {
        "unknown".into()
    }
}

/// COM se cierra al final del mismo hilo, después de soltar sus interfaces.
pub struct ComApartment;

impl Drop for ComApartment {
    fn drop(&mut self) {
        // SAFETY: el guardia solo se crea tras inicializar COM con éxito en este hilo.
        unsafe { CoUninitialize() };
    }
}

pub fn init_com() -> Result<Option<ComApartment>> {
    // SAFETY: se inicializa COM en el hilo actual.
    let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    if hr == RPC_E_CHANGED_MODE {
        // Otro código ya inicializó este hilo. No nos toca cerrar su apartment.
        return Ok(None);
    }
    hr.ok().context("CoInitializeEx falló")?;
    Ok(Some(ComApartment))
}

/// El dispositivo pedido o el predeterminado, listo para capturar.
fn activate_device(data_flow: EDataFlow, uid: Option<&str>) -> Result<(IAudioClient, OpenDevice)> {
    let device = match uid {
        // SAFETY: COM está iniciado en este hilo y el identificador se copia.
        Some(uid) => unsafe { devices::enumerator()?.GetDevice(&windows::core::HSTRING::from(uid)) }
            .context("el micrófono elegido no está conectado")?,
        None => devices::default_device(data_flow)?,
    };
    let open = OpenDevice { uid: devices::device_id(&device)?, name: devices::device_name(&device) };
    // SAFETY: la interfaz devuelta es una referencia COM de nuestra propiedad.
    let client = unsafe { device.Activate::<IAudioClient>(CLSCTX_ALL, None)? };
    Ok((client, open))
}

/// Dispositivo del que sale (o en el que suena) lo que se graba.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct OpenDevice {
    uid: String,
    name: String,
}

/// Memoria prestada a WASAPI. El callback conserva una referencia hasta que
/// termina la operación, también si el hilo de captura deja de esperarla.
struct ActivationParams {
    variant: ManuallyDrop<PROPVARIANT>,
    _blob: Arc<AUDIOCLIENT_ACTIVATION_PARAMS>,
}

// SAFETY: tras construirlo nadie escribe en el PROPVARIANT ni en el BLOB.
// El puntero del PROPVARIANT apunta al BLOB compartido, cuya dirección es estable.
// WASAPI los recibe como entrada de solo lectura y el último Arc libera el BLOB.
unsafe impl Send for ActivationParams {}
// SAFETY: el mismo préstamo de solo lectura permite compartirlo entre hilos.
unsafe impl Sync for ActivationParams {}

fn activate_process_loopback(pid: u32) -> Result<IAudioClient> {
    let blob = Arc::new(AUDIOCLIENT_ACTIVATION_PARAMS {
        ActivationType: AUDIOCLIENT_ACTIVATION_TYPE_PROCESS_LOOPBACK,
        Anonymous: AUDIOCLIENT_ACTIVATION_PARAMS_0 {
            ProcessLoopbackParams: AUDIOCLIENT_PROCESS_LOOPBACK_PARAMS {
                TargetProcessId: pid,
                ProcessLoopbackMode: PROCESS_LOOPBACK_MODE_INCLUDE_TARGET_PROCESS_TREE,
            },
        },
    });
    let mut variant = ManuallyDrop::new(PROPVARIANT::default());
    // SAFETY: VT_BLOB selecciona el miembro que ponemos en la unión. Igual que
    // en ApplicationLoopback, el llamador posee el BLOB y lo mantiene vivo
    // hasta el callback. ManuallyDrop evita que PropVariantClear libere ese
    // puntero prestado. El Arc se libera con el asignador que lo reservó.
    unsafe {
        (*variant.Anonymous.Anonymous).vt = VT_BLOB;
        (*variant.Anonymous.Anonymous).Anonymous.blob = BLOB {
            cbSize: std::mem::size_of::<AUDIOCLIENT_ACTIVATION_PARAMS>() as u32,
            pBlobData: Arc::as_ptr(&blob).cast_mut().cast(),
        };
    }
    let params = Arc::new(ActivationParams { variant, _blob: blob });

    // La activación avisa por el handler; el subproceso COM que lo invoca es
    // ajeno a este hilo, así que la señalización debe ser Sync (Mutex+Condvar).
    // `implement` genera un objeto COM ágil (IAgileObject+IMarshal por defecto
    // en windows-rs) y `done` es Arc<Completion>, Sync, así que el acceso
    // desde el subproceso de COM es correcto.
    let done = Arc::new(Completion::default());
    let handler: IActivateAudioInterfaceCompletionHandler =
        ActivationHandler { done: done.clone(), _params: params.clone() }.into();

    // SAFETY: WASAPI toma su propia referencia COM al callback mientras la
    // operación esté pendiente. El callback mantiene vivos ambos parámetros.
    let operation: IActivateAudioInterfaceAsyncOperation = unsafe {
        ActivateAudioInterfaceAsync(
            VIRTUAL_AUDIO_DEVICE_PROCESS_LOOPBACK,
            &IAudioClient::IID,
            Some(&*params.variant),
            &handler,
        )
    }?;

    if !done.wait_for_completion(Duration::from_secs(6)) {
        bail!("la activación del loopback no terminó en 6 s");
    }

    let mut activation_result = windows::core::HRESULT(0);
    let mut activated: Option<IUnknown> = None;
    // SAFETY: firma COM de IActivateAudioInterfaceAsyncOperation; se recuperan
    // el HRESULT y la interfaz pedida (IAudioClient). Conversión explícita del
    // error para no fiar la coerción del `?` entre tipos de error distintos.
    unsafe { operation.GetActivateResult(&mut activation_result, &mut activated) }
        .map_err(|error| anyhow::anyhow!("GetActivateResult: {error}"))?;
    activation_result
        .ok()
        .map_err(|error| anyhow::anyhow!("activación del loopback: {error}"))?;
    let client = activated
        .context("la activación terminó sin devolver la interfaz")?
        .cast::<IAudioClient>()?;
    Ok(client)
}

#[derive(Default)]
struct Completion {
    state: Mutex<bool>,
    progress: Condvar,
}

impl Completion {
    fn wait_for_completion(&self, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        while !*state {
            let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
                return false;
            };
            if remaining.is_zero() {
                return false;
            }
            let (next, _) = self
                .progress
                .wait_timeout(state, remaining)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state = next;
        }
        true
    }

    fn notify_completed(&self) {
        if let Ok(mut state) = self.state.lock() {
            *state = true;
            self.progress.notify_all();
        }
    }
}

#[implement(IActivateAudioInterfaceCompletionHandler)]
struct ActivationHandler {
    done: Arc<Completion>,
    _params: Arc<ActivationParams>,
}

impl IActivateAudioInterfaceCompletionHandler_Impl for ActivationHandler_Impl {
    fn ActivateCompleted(
        &self,
        _activate_operation: Ref<IActivateAudioInterfaceAsyncOperation>,
    ) -> windows::core::Result<()> {
        // El resultado real (HRESULT + interfaz) se lee después con
        // GetActivateResult desde el hilo de captura: aquí solo avisamos.
        self.done.notify_completed();
        Ok(())
    }
}

// Aserción silenciosa: el handler se toca desde un subproceso de COM, así que
// su tipo interior debe ser Sync (más estricto de lo que el compilador
// comprueba sin esta línea).
const _: () = {
    const fn assert_sync<T: Sync>() {}
    assert_sync::<ActivationHandler>();
};

/// Formato de salida del micrófono: 16 kHz, mono, s16 extensible. El motor
/// convierte gracias a AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM.
fn extensible_16k_mono_s16() -> WAVEFORMATEXTENSIBLE {
    WAVEFORMATEXTENSIBLE {
        Format: WAVEFORMATEX {
            wFormatTag: WAVE_FORMAT_EXTENSIBLE as u16,
            nChannels: 1,
            nSamplesPerSec: OUTPUT_SAMPLE_RATE,
            nAvgBytesPerSec: OUTPUT_SAMPLE_RATE * 2,
            nBlockAlign: 2,
            wBitsPerSample: 16,
            cbSize: (std::mem::size_of::<WAVEFORMATEXTENSIBLE>()
                - std::mem::size_of::<WAVEFORMATEX>()) as u16,
        },
        Samples: WAVEFORMATEXTENSIBLE_0 { wValidBitsPerSample: 16 },
        dwChannelMask: 0x4, // SPEAKER_FRONT_CENTER: mono
        SubFormat: KSDATAFORMAT_SUBTYPE_PCM,
    }
}

/// Lo que aguanta WASAPI sin que nadie lea, en unidades de 100 ns: 2 s. Con 0
/// elige el mínimo (unos 20 ms) y un equipo ocupado transcribiendo pierde voz.
/// No añade retraso: se lee en cuanto llega.
const BUFFER: i64 = 20_000_000;

/// Captura ya arrancada y su formato. WASAPI remuestrea el micrófono a
/// 16 kHz mono s16. El loopback conserva el formato de la salida.
struct TrackStream {
    device: OpenDevice,
    client: IAudioClient,
    capture_client: IAudioCaptureClient,
    src_rate: u32,
    channels: u16,
    /// Bytes por marco de origen (2 en el micrófono s16).
    bytes_per_frame: usize,
    float_data: bool,
    /// Micrófono: sin reprocesar, es s16 mono 16 kHz tal cual.
    direct: bool,
}

/// Activa, inicializa y arranca la captura del `Source`.
fn stream_source(source: &Source) -> Result<TrackStream> {
    match source {
        Source::Mic { uid } => {
            let (client, device) = activate_device(eCapture, uid.as_deref()).context("Activar el micrófono")?;
            let format = extensible_16k_mono_s16();
            // SAFETY: firma COM de IAudioClient::Initialize. AUTOCONVERTPCM pide al
            // motor que convierta al formato dado; en modo compartido hnsPeriodicity debe ser 0.
            unsafe {
                client.Initialize(
                    AUDCLNT_SHAREMODE_SHARED,
                    AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY,
                    BUFFER,
                    0,
                    std::ptr::addr_of!(format).cast(),
                    None,
                )?;
                // SAFETY: firma COM; arranca la captura del cliente ya inicializado.
                client.Start()?;
                // SAFETY: GetService pide la interfaz IAudioCaptureClient del mismo objeto.
            }
            let capture_client: IAudioCaptureClient = unsafe { client.GetService() }?;
            Ok(TrackStream {
                device,
                client,
                capture_client,
                src_rate: OUTPUT_SAMPLE_RATE,
                channels: 1,
                bytes_per_frame: 2,
                float_data: false,
                direct: true,
            })
        }
        Source::ProcessLoopback { .. } | Source::RenderLoopback => {
            // El loopback por proceso no ofrece GetMixFormat. Se usa el
            // formato de la salida por defecto, igual que en la captura previa.
            let (renderer, device) = activate_device(eRender, None).context("Activar la salida por defecto")?;
            let client = match source {
                Source::ProcessLoopback { pid } => activate_process_loopback(*pid)?,
                _ => renderer.clone(),
            };
            // SAFETY: GetMixFormat reserva un WAVEFORMATEX, con una extensión
            // cuando la etiqueta y cbSize así lo indican. Se libera tras
            // Initialize o al rechazar el formato.
            let mix_ptr = unsafe { renderer.GetMixFormat() }.context("Leer el formato de la salida")?;
            if mix_ptr.is_null() {
                bail!("la salida no devolvió un formato de audio");
            }
            // SAFETY: el puntero devuelto es válido y la extensión se lee
            // solo si está presente. Los campos empaquetados se copian.
            let (src_rate, channels, bytes_per_frame, bits, pcm, float_data) = unsafe {
                let base = *mix_ptr;
                let extensible = base.wFormatTag == WAVE_FORMAT_EXTENSIBLE as u16 && base.cbSize >= 22;
                let (pcm, float_data) = if extensible {
                    let subtype = std::ptr::addr_of!((*mix_ptr.cast::<WAVEFORMATEXTENSIBLE>()).SubFormat)
                        .read_unaligned();
                    (subtype == KSDATAFORMAT_SUBTYPE_PCM, subtype == KSDATAFORMAT_SUBTYPE_IEEE_FLOAT)
                } else {
                    (base.wFormatTag == WAVE_FORMAT_PCM, base.wFormatTag == WAVE_FORMAT_IEEE_FLOAT)
                };
                (
                    base.nSamplesPerSec,
                    base.nChannels,
                    base.nBlockAlign,
                    base.wBitsPerSample,
                    pcm,
                    float_data,
                )
            };
            let supported = ((pcm && bits == 16) || (float_data && bits == 32))
                && src_rate > 0
                && channels > 0
                && u32::from(bytes_per_frame) * 8 == u32::from(channels) * u32::from(bits);
            eprintln!(
                "acta-win: {source:?}: formato de salida: {src_rate} Hz, {channels} canales, {bits} bits"
            );

            // SAFETY: Initialize con el formato del render. AUDCLNT_STREAMFLAGS_LOOPBACK
            // es obligatorio con el dispositivo virtual: sin él, Initialize devuelve
            // AUDCLNT_E_INVALID_STREAM_FLAG (0x88890021, medido en esta máquina).
            let initialized = supported.then(|| unsafe {
                client.Initialize(AUDCLNT_SHAREMODE_SHARED, AUDCLNT_STREAMFLAGS_LOOPBACK, BUFFER, 0, mix_ptr, None)
            });
            // SAFETY: el formato de GetMixFormat se libera con CoTaskMemFree
            // tras Initialize, o directamente si se rechazó el formato.
            unsafe { CoTaskMemFree(Some(mix_ptr.cast())) };
            initialized
                .context("formato de salida no compatible; se admite PCM de 16 bits o float de 32 bits")?
                .map_err(|error| anyhow::anyhow!("Initialize del loopback: {error}"))?;
            // SAFETY: firma COM; arranca la captura del cliente ya inicializado.
            unsafe { client.Start() }.map_err(|error| anyhow::anyhow!("Start del loopback: {error}"))?;
            // SAFETY: GetService pide la interfaz IAudioCaptureClient del mismo objeto.
            let capture_client: IAudioCaptureClient = unsafe { client.GetService() }
                .map_err(|error| anyhow::anyhow!("GetService del loopback: {error}"))?;
            Ok(TrackStream {
                device,
                client,
                capture_client,
                src_rate,
                channels,
                bytes_per_frame: bytes_per_frame as usize,
                float_data,
                direct: false,
            })
        }
    }
}

/// SAFETY: con datos válidos y sin el indicador SILENT, el puntero debe
/// apuntar a `len` bytes legibles hasta que termine esta llamada.
unsafe fn copy_packet(bytes: &mut Vec<u8>, data: *const u8, len: usize, flags: u32) {
    bytes.clear();
    if len == 0 || data.is_null() || flags & AUDCLNT_BUFFERFLAGS_SILENT.0 as u32 != 0 {
        bytes.resize(len, 0);
    } else {
        // SAFETY: solo se lee un paquete de datos válido y se copia antes de ReleaseBuffer.
        bytes.extend_from_slice(unsafe { std::slice::from_raw_parts(data, len) });
    }
}

/// Por qué se dejó de leer un flujo.
enum LoopEnd {
    Stopped,
    /// Hay que abrir otro: cambió el objetivo o el dispositivo predeterminado.
    Reopen(&'static str),
}

/// Drena paquetes WASAPI y emite frames a 16 kHz. En pausa se descarta el audio.
fn track_loop(
    stream: &TrackStream,
    io: &TrackIo,
    controls: &Shared,
    clock: &mut SilenceClock,
    changed: &mut dyn FnMut(&TrackStream) -> Option<&'static str>,
) -> Result<LoopEnd> {
    let (paused, stop) = (&controls.paused, &controls.stop);
    // Sondeo cada 5 ms: el ciclo drena todo lo pendiente en cada vuelta y BUFFER
    // da margen de sobra si el sistema no nos despierta a tiempo.
    let poll = Duration::from_millis(5);
    // Parada: plazo máximo para drenar lo que queda en el buffer compartido
    // de WASAPI (mac drena hasta GetNextPacketSize()==0). Acotado porque si
    // el proceso sigue sonando el buffer nunca se agota: pasado el plazo se
    // descarta el resto y queda constancia por stderr, nunca en silencio.
    let drain_limit = Duration::from_millis(1_000);
    let mut packet_bytes: Vec<u8> = Vec::new();
    let mut resampler = Resampler::default();
    let mut discontinuities = 0u64;
    // El micrófono ha perdido audio y aún no se ha compensado.
    let mut mic_gap = false;
    let mut was_paused = paused.load(Ordering::Relaxed);
    let mut drain_deadline: Option<Instant> = None;
    let mut end = LoopEnd::Stopped;
    loop {
        if let Some(deadline) = drain_deadline {
            if Instant::now() >= deadline {
                eprintln!(
                    "acta-win: pista {}: el drenado de la parada superó 1 s: se descarta lo que quede en el buffer",
                    track_label(io.track)
                );
                break;
            }
        } else if stop.load(Ordering::Relaxed) {
            // Orden de parada: drenar lo pendiente ANTES de cerrar la pista.
            // Cortar aquí directamente tiraba los paquetes que quedaban en el
            // buffer de WASAPI (cientos de ms) y la cola de la reunión se
            // trunciaba sin error.
            drain_deadline = Some(Instant::now() + drain_limit);
        }
        if drain_deadline.is_none()
            && let Some(reason) = changed(stream)
        {
            end = LoopEnd::Reopen(reason);
            break;
        }
        let paused_now = paused.load(Ordering::Relaxed);
        if paused_now && !was_paused {
            io.discard();
            resampler = Resampler::default();
        }
        if was_paused && !paused_now {
            clock.restart(Instant::now());
        }
        was_paused = paused_now;
        // SAFETY: firma COM de IAudioCaptureClient::GetNextPacketSize.
        let packet = unsafe { stream.capture_client.GetNextPacketSize() }?;
        if packet == 0 {
            if drain_deadline.is_some() {
                break; // drenado completo: nada pendiente en el buffer
            }
            // El loopback solo entrega si suena algo. El micrófono entrega siempre,
            // salvo que pierda audio: sin rellenarlo, lo que dices después se
            // adelantaría respecto a los demás.
            if (!stream.direct || mic_gap) && !paused_now {
                let missing = clock.missing(Instant::now());
                if missing > 0 {
                    mic_gap = false;
                    clock.sent(missing);
                    if !io.push(&vec![0; missing]) {
                        break;
                    }
                    continue;
                }
            }
            thread::sleep(poll);
            continue;
        }
        let mut data: *mut u8 = std::ptr::null_mut();
        let mut frames = 0u32;
        let mut flags = 0u32;
        // SAFETY: firma COM; `data` apunta a datos válidos para `frames`
        // marcos hasta el ReleaseBuffer, así que se copia antes de liberar.
        unsafe { stream.capture_client.GetBuffer(&mut data, &mut frames, &mut flags, None, None)? };
        let len = frames as usize * stream.bytes_per_frame;
        // SAFETY: WASAPI presta el paquete hasta ReleaseBuffer. copy_packet
        // solo lee del puntero si hay datos; en los demás casos genera silencio.
        unsafe {
            copy_packet(&mut packet_bytes, data, len, flags);
            stream.capture_client.ReleaseBuffer(frames)?;
        }
        if flags & AUDCLNT_BUFFERFLAGS_DATA_DISCONTINUITY.0 as u32 != 0 {
            discontinuities += 1;
            mic_gap = stream.direct;
            // La primera, la segunda, la cuarta…: un equipo saturado da miles.
            if discontinuities.is_power_of_two() {
                eprintln!(
                    "acta-win: pista {}: discontinuidad WASAPI ({discontinuities} en total)",
                    track_label(io.track)
                );
            }
        }
        if paused_now {
            continue; // drenado y tirado: la pausa no emite audio
        }
        let samples = resampler.convert(
            &packet_bytes,
            stream.src_rate,
            stream.channels,
            stream.float_data,
            stream.direct,
        );
        if samples.is_empty() {
            continue;
        }
        clock.sent(samples.len());
        if !io.push(&samples) {
            break; // el cliente se fue: parar la pista
        }
    }
    // SAFETY: firma COM; detiene la captura al salir del bucle.
    let stopped = unsafe { stream.client.Stop() };
    if matches!(end, LoopEnd::Stopped) {
        stopped?;
    }
    Ok(end)
}

/// Lo que comparten las pistas y quien las controla.
#[derive(Default)]
struct Shared {
    paused: AtomicBool,
    stop: AtomicBool,
    /// Qué se graba en la pista del sistema. Cambia con `capture.retarget`.
    system: Mutex<Option<Source>>,
    generation: AtomicU64,
}

/// Cada cuánto se mira si cambió el dispositivo predeterminado.
const DEVICE_CHECK: Duration = Duration::from_secs(1);
/// Cuánto se insiste si el dispositivo desaparece a mitad de la grabación.
const REOPEN_LIMIT: Duration = Duration::from_secs(20);

fn track_main(track: TrackName, mic: Source, io: &TrackIo, shared: &Shared) {
    crate::priority::urgent();
    let current = || match track {
        TrackName::Mic => mic.clone(),
        TrackName::System => acta_sidecar_kit::lock(&shared.system).clone().unwrap_or(Source::RenderLoopback),
    };
    let result = (|| -> Result<()> {
        let _com = init_com()?;
        // Un solo reloj para toda la pista: al reabrir, el hueco se rellena con
        // silencio y los minutos siguen cuadrando con la otra.
        let mut clock = SilenceClock::new(Instant::now());
        let mut opened: Option<OpenDevice> = None;
        let mut lost: Option<Instant> = None;
        let mut reason = "device_lost";
        while !shared.stop.load(Ordering::Relaxed) {
            let generation = shared.generation.load(Ordering::Acquire);
            let mut source = current();
            if lost.is_some() && matches!(source, Source::Mic { uid: Some(_) }) {
                // El micrófono elegido se ha desconectado: sigue con el que haya.
                source = Source::Mic { uid: None };
            }
            let stream = match stream_source(&source) {
                Ok(stream) => stream,
                Err(error) if opened.is_none() => return Err(error),
                Err(error) => {
                    if lost.get_or_insert_with(Instant::now).elapsed() > REOPEN_LIMIT {
                        return Err(error.context("el dispositivo de audio no ha vuelto"));
                    }
                    thread::sleep(Duration::from_millis(500));
                    continue;
                }
            };
            if let Some(before) = &opened {
                if shared.paused.load(Ordering::Relaxed) {
                    clock.restart(Instant::now());
                } else {
                    let missing = clock.missing(Instant::now());
                    clock.sent(missing);
                    if missing > 0 && !io.push(&vec![0; missing]) {
                        return Ok(());
                    }
                }
                if *before != stream.device {
                    io.device_changed(Some(stream.device.uid.clone()), Some(stream.device.name.clone()), reason);
                }
            }
            opened = Some(stream.device.clone());
            lost = None;
            let flow = if track == TrackName::Mic { eCapture } else { eRender };
            let follows_default = !matches!(source, Source::Mic { uid: Some(_) });
            let mut next_check = Instant::now() + DEVICE_CHECK;
            let mut changed = |stream: &TrackStream| {
                if track == TrackName::System && shared.generation.load(Ordering::Acquire) != generation {
                    return Some("retarget");
                }
                if !follows_default || Instant::now() < next_check {
                    return None;
                }
                next_check = Instant::now() + DEVICE_CHECK;
                let default = devices::default_device(flow).and_then(|d| devices::device_id(&d)).ok()?;
                (default != stream.device.uid).then_some("default_changed")
            };
            match track_loop(&stream, io, shared, &mut clock, &mut changed) {
                Ok(LoopEnd::Stopped) => return Ok(()),
                Ok(LoopEnd::Reopen(why)) => reason = why,
                Err(error) => {
                    // AUDCLNT_E_DEVICE_INVALIDATED y parecidos: se reabre.
                    eprintln!("acta-win: pista {}: {error:#}; se vuelve a abrir", track_label(io.track));
                    reason = "device_lost";
                    lost = Some(Instant::now());
                }
            }
        }
        Ok(())
    })();
    if let Err(error) = result {
        io.fail(format!("{error:#}"));
    }
}

/// Qué grabar para esos procesos o apps, y los PID que cubre. Windows graba un
/// árbol de procesos o la mezcla entera: con varias apps, la mezcla entera
/// (lista de PID vacía, que es como se dice en el contrato).
fn system_source(pids: &[i32], bundle_ids: &[String]) -> (Source, Vec<i32>) {
    let mut wanted = pids.to_vec();
    if !bundle_ids.is_empty() {
        let running = devices::audio_processes().unwrap_or_default();
        for app in running {
            let mut names = app.aliases;
            names.push(app.app.bundle_id);
            if bundle_ids.iter().any(|b| matching::matches(b, &names)) {
                wanted.push(app.app.pid);
            }
        }
    }
    match processes::snapshot().common_root(&wanted) {
        Some(pid) => {
            wanted.sort_unstable();
            wanted.dedup();
            (Source::ProcessLoopback { pid }, wanted)
        }
        None => {
            if !wanted.is_empty() {
                eprintln!("acta-win: varias apps a la vez: se graba toda la salida de audio");
            }
            (Source::RenderLoopback, vec![])
        }
    }
}

pub struct WinLauncher;

impl TrackLauncher for WinLauncher {
    fn os_version(&self) -> String {
        windows_version()
    }

    fn launch(&mut self, args: &CaptureStartArgs, out: &SyncSender<Outgoing>) -> Result<SpawnedTracks, LaunchError> {
        let uid = args.mic.device_uid.clone().filter(|u| !u.is_empty());
        let mut mic_device = None;
        if args.mic.enabled {
            let inputs = devices::list().map(|d| d.inputs).unwrap_or_default();
            mic_device = match &uid {
                Some(uid) => Some(inputs.iter().find(|d| d.uid == *uid).ok_or_else(|| LaunchError {
                    code: ErrorCode::NotFound,
                    message: format!("no input device with uid {uid}"),
                })?),
                None => inputs.iter().find(|d| d.is_default),
            }
            .map(|d| d.name.clone());
        }
        let shared = Arc::new(Shared::default());
        let mut system_pids = vec![];
        if args.system.enabled {
            let (source, pids) = system_source(&args.system.pids, &args.system.bundle_ids);
            *acta_sidecar_kit::lock(&shared.system) = Some(source);
            system_pids = pids;
        }
        let mut controls = Box::new(RealControls { shared, tracks: Vec::new() });
        for (enabled, track) in [(args.mic.enabled, TrackName::Mic), (args.system.enabled, TrackName::System)] {
            if !enabled {
                continue;
            }
            let io = TrackIo::new(out.clone(), track, args.frame_ms);
            let worker = thread::Builder::new().name(format!("acta-win-{}", track_label(track))).spawn({
                let (io, shared, mic) = (io.clone(), controls.shared.clone(), Source::Mic { uid: uid.clone() });
                move || track_main(track, mic, &io, &shared)
            });
            match worker {
                Ok(worker) => controls.tracks.push((worker, io)),
                // Una pista que no pueda arrancar tampoco impide grabar la otra.
                Err(error) => io.fail(format!("no se pudo crear el hilo de captura: {error}")),
            }
        }
        Ok(SpawnedTracks { mic_device, system_pids, controls })
    }
}

struct RealControls {
    shared: Arc<Shared>,
    tracks: Vec<(thread::JoinHandle<()>, Arc<TrackIo>)>,
}

impl TrackControls for RealControls {
    fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    fn retarget(&self, pids: &[i32], bundle_ids: &[String]) -> Result<Vec<i32>, LaunchError> {
        let (source, pids) = system_source(pids, bundle_ids);
        let mut slot = acta_sidecar_kit::lock(&self.shared.system);
        let Some(current) = slot.as_mut() else {
            return Err(LaunchError { code: ErrorCode::NotFound, message: "system track not running".into() });
        };
        // Reabrir corta unos milisegundos: solo si de verdad cambia algo.
        if *current != source {
            *current = source;
            self.shared.generation.fetch_add(1, Ordering::Release);
        }
        Ok(pids)
    }

    fn stop_and_join(self: Box<Self>) {
        self.shared.stop.store(true, Ordering::Relaxed);
        stop_tracks(self.tracks, Instant::now() + Duration::from_secs(7));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    #[test]
    fn copying_a_silent_packet_never_reads_the_pointer() {
        let mut bytes = vec![255; 10];
        let stale_data = [255; 8];
        // SAFETY: el único puntero no nulo con frames usa un array de 8 bytes.
        unsafe {
            copy_packet(&mut bytes, stale_data.as_ptr(), 8, AUDCLNT_BUFFERFLAGS_SILENT.0 as u32);
            assert_eq!(bytes, [0; 8]);
            copy_packet(&mut bytes, std::ptr::null(), 4, 0);
            assert_eq!(bytes, [0; 4]);
            copy_packet(&mut bytes, std::ptr::null(), 0, 0);
            assert!(bytes.is_empty());
            copy_packet(&mut bytes, stale_data.as_ptr(), 8, 0);
            assert_eq!(bytes, stale_data);
        }
    }

    #[test]
    fn loopback_records_one_app_or_the_whole_mix() {
        let me = std::process::id();
        let mine = processes::snapshot().root(me);
        let me = me.cast_signed();
        assert_eq!(system_source(&[], &[]), (Source::RenderLoopback, vec![]));
        assert_eq!(system_source(&[me], &[]), (Source::ProcessLoopback { pid: mine }, vec![me]));
        // El PID 4 («System») es de otra app: solo cabe la mezcla entera.
        assert_eq!(system_source(&[me, 4], &[]), (Source::RenderLoopback, vec![]));
        assert_eq!(system_source(&[], &["no-existe.exe".into()]), (Source::RenderLoopback, vec![]));
    }

    #[test]
    fn retarget_only_reopens_when_the_target_changes() {
        let shared = Arc::new(Shared::default());
        let controls = RealControls { shared: shared.clone(), tracks: vec![] };
        assert!(controls.retarget(&[], &[]).is_err(), "sin pista del sistema no hay qué cambiar");
        *acta_sidecar_kit::lock(&shared.system) = Some(Source::RenderLoopback);
        controls.retarget(&[], &[]).unwrap();
        assert_eq!(shared.generation.load(Ordering::Relaxed), 0);
        let me = std::process::id().cast_signed();
        assert_eq!(controls.retarget(&[me], &[]).unwrap(), [me]);
        assert_eq!(shared.generation.load(Ordering::Relaxed), 1);
    }

    use super::*;
}
