//! Bucle principal: stdin → sesión, y todo lo que sale → stdout, una línea por
//! mensaje. EOF en stdin para la captura y termina con código 0.

use crate::protocol::{MAX_LINE_BYTES, Outgoing};
use crate::session::{CHANNEL_CAPACITY, Outcome, Services, Session, TrackLauncher};
use std::io::{BufRead, Write};
use std::process::ExitCode;
use std::sync::mpsc::{Receiver, sync_channel};

fn write_loop(rx: Receiver<Outgoing>, mut out: impl Write) {
    for outgoing in rx {
        match outgoing.to_line() {
            Ok(line) => {
                if writeln!(out, "{line}").and_then(|()| out.flush()).is_err() {
                    break;
                }
            }
            Err(error) => eprintln!("sidecar: línea no serializable: {error}"),
        }
    }
}

/// Atiende el protocolo por stdin y stdout hasta `shutdown` o EOF. `urgent` se
/// llama en el hilo que entrega el audio, por si el sistema deja darle prioridad.
pub fn run<L: TrackLauncher>(launcher: L, services: Box<dyn Services>, urgent: fn()) -> ExitCode {
    let code = serve(std::io::stdin().lock(), std::io::stdout(), launcher, services, urgent);
    ExitCode::from(u8::try_from(code).unwrap_or(1))
}

fn serve<L: TrackLauncher>(
    input: impl BufRead,
    output: impl Write + Send + 'static,
    launcher: L,
    services: Box<dyn Services>,
    urgent: fn(),
) -> i32 {
    let (tx, rx) = sync_channel(CHANNEL_CAPACITY);
    let writer = std::thread::Builder::new().name("stdout".into()).spawn(move || {
        urgent();
        write_loop(rx, output);
    });
    let mut session = Session::new(tx, launcher).with_services(services);
    let mut outcome = Outcome::Continue;
    let mut aborted = false;
    for line in input.split(b'\n') {
        match line {
            Ok(bytes) if bytes.len() > MAX_LINE_BYTES => {
                eprintln!("sidecar: línea de {} bytes supera el tope, descartada", bytes.len());
            }
            Ok(bytes) => {
                let text = String::from_utf8_lossy(&bytes);
                if text.trim().is_empty() {
                    continue;
                }
                outcome = session.handle(text.trim_end_matches('\r'));
                if outcome != Outcome::Continue {
                    break;
                }
            }
            Err(error) => {
                eprintln!("sidecar: error leyendo stdin: {error}");
                aborted = true;
                break;
            }
        }
    }
    session.on_exit();
    drop(session);
    crate::track::set_tap(None);
    // Un trabajo largo puede seguir con su copia de la salida: no se le espera.
    if let Ok(writer) = writer {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while !writer.is_finished() && std::time::Instant::now() < deadline {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }
    if aborted { 1 } else { outcome.code().unwrap_or(0) }
}
