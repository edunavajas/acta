//! `clipboard.*`: los recortes que copia la persona mientras graba entran como
//! capturas de la reunión. Port de `ClipboardImport.swift`.

use crate::image_ops::{RingFrame, encode};
use crate::platform::{Platform, PlatformResult, err};
use crate::protocol::{Outgoing, now_unix_ms, wire_event};
use crate::wire::{CaptureReasonName, ClipboardStartArgs, ErrorCode, Event};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::SyncSender;
use std::thread::JoinHandle;
use std::time::Duration;

const EVERY: Duration = Duration::from_millis(700);
const JPEG_QUALITY: u8 = 85;

#[derive(Default)]
pub struct ClipboardService {
    running: Option<(Arc<AtomicBool>, JoinHandle<()>)>,
}

impl ClipboardService {
    pub fn start(&mut self, platform: &dyn Platform, args: ClipboardStartArgs, out: SyncSender<Outgoing>) -> PlatformResult<()> {
        self.stop();
        std::fs::create_dir_all(&args.out_dir).map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        let mut watch = platform.clipboard()?;
        let stop = Arc::new(AtomicBool::new(false));
        let worker = std::thread::Builder::new()
            .name("clipboard".into())
            .spawn({
                let stop = stop.clone();
                move || {
                    while !stop.load(Ordering::Relaxed) {
                        std::thread::sleep(EVERY);
                        let frame = match watch.poll() {
                            Ok(Some(f)) => f,
                            Ok(None) => continue,
                            Err(e) => {
                                eprintln!("sidecar: portapapeles: {}", e.message);
                                continue;
                            }
                        };
                        let Some(image) = encode(frame, args.max_width, JPEG_QUALITY) else { continue };
                        let frame = RingFrame { at_unix_ms: now_unix_ms(), image };
                        match crate::screen::save(&frame, CaptureReasonName::Manual, &args.out_dir, None) {
                            Ok(ev) => {
                                if out.send(wire_event(&Event::ClipboardImage(ev))).is_err() {
                                    return;
                                }
                            }
                            Err(e) => eprintln!("sidecar: no se pudo guardar el recorte: {e}"),
                        }
                    }
                }
            })
            .map_err(|e| err(ErrorCode::Internal, e.to_string()))?;
        self.running = Some((stop, worker));
        Ok(())
    }

    pub fn stop(&mut self) {
        if let Some((stop, worker)) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
            let _ = worker.join();
        }
    }
}
