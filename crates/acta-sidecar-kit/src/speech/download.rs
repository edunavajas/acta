//! Descarga de los modelos: se reanuda donde quedó y se comprueba el SHA-256
//! antes de dar por bueno el fichero.

use super::models::{self, ModelFile};
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::io::{Read, Write};
use std::path::Path;

const ATTEMPTS: u32 = 4;

fn hash(path: &Path) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hasher)?;
    Ok(hasher.finalize().iter().fold(String::new(), |mut s, b| {
        let _ = write!(s, "{b:02x}");
        s
    }))
}

/// Descarga lo que falte de `role`. `progress` recibe la fracción total.
pub fn ensure(root: &Path, role: &str, progress: &dyn Fn(f32)) -> Result<(), String> {
    let missing = models::missing(root, role);
    let total: u64 = missing.iter().map(|f| f.size).sum();
    let mut done = 0;
    for file in missing {
        let mut last = String::new();
        let ok = (0..ATTEMPTS).any(|n| {
            if n > 0 {
                std::thread::sleep(std::time::Duration::from_secs(2u64.pow(n)));
            }
            fetch(root, role, file, &|got| progress((done + got) as f32 / total as f32)).map_err(|e| last = e).is_ok()
        });
        if !ok {
            return Err(format!("no se pudo descargar {}: {last}", file.name));
        }
        done += file.size;
    }
    Ok(())
}

fn fetch(root: &Path, role: &str, file: &ModelFile, progress: &dyn Fn(u64)) -> Result<(), String> {
    let target = models::path(root, role, file.name);
    let part = target.with_extension("part");
    let text = |e: std::io::Error| e.to_string();
    std::fs::create_dir_all(root.join(role)).map_err(text)?;
    let have = std::fs::metadata(&part).map_or(0, |m| m.len());
    if have != file.size {
        let have = if have > file.size { 0 } else { have };
        let url = format!("https://huggingface.co/{}/resolve/main/{}", file.repo, file.remote);
        let mut request = ureq::get(&url);
        if have > 0 {
            request = request.header("Range", format!("bytes={have}-"));
        }
        let mut response = request.call().map_err(|e| e.to_string())?;
        // Sin 206 el servidor manda el fichero entero: se empieza de cero.
        let mut got = if response.status().as_u16() == 206 { have } else { 0 };
        let mut out = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .append(got > 0)
            .truncate(got == 0)
            .open(&part)
            .map_err(text)?;
        let mut body = response.body_mut().as_reader();
        let mut buf = vec![0u8; 256 * 1024];
        loop {
            let n = body.read(&mut buf).map_err(text)?;
            if n == 0 {
                break;
            }
            out.write_all(&buf[..n]).map_err(text)?;
            got += n as u64;
            progress(got);
        }
        out.sync_all().map_err(text)?;
        if got != file.size {
            return Err(format!("descarga incompleta: {got} de {} bytes", file.size));
        }
    }
    if hash(&part).map_err(text)? != file.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err("el fichero descargado no coincide con su SHA-256".into());
    }
    std::fs::rename(&part, &target).map_err(text)
}
