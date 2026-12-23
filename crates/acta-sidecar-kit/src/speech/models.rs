//! Modelos de voz de Windows y Linux: qué ficheros son, dónde viven y si están
//! completos. Todos con licencia compatible con GPL-3.0:
//!
//! | rol | modelo | licencia |
//! |---|---|---|
//! | asr | NVIDIA Parakeet TDT 0.6B v3 (ONNX int8), el mismo que en macOS | CC-BY-4.0 |
//! | diarizer | pyannote segmentation 3.0 + WeSpeaker ResNet34-LM (VoxCeleb) | MIT + CC-BY-4.0 |
//! | vad | Silero VAD v5 | MIT |

use crate::wire::ModelStatusWire;
use std::path::{Path, PathBuf};

pub struct ModelFile {
    pub name: &'static str,
    pub repo: &'static str,
    pub remote: &'static str,
    pub size: u64,
    pub sha256: &'static str,
}

const ASR: &str = "csukuangfj/sherpa-onnx-nemo-parakeet-tdt-0.6b-v3-int8";

pub const ASR_FILES: &[ModelFile] = &[
    ModelFile {
        name: "encoder.int8.onnx",
        repo: ASR,
        remote: "encoder.int8.onnx",
        size: 653_312_901,
        sha256: "269c3819b33395c9a85b68afa6378d76cb52ccb2f38cb9e657285c23e0a1ebe8",
    },
    ModelFile {
        name: "decoder.int8.onnx",
        repo: ASR,
        remote: "decoder.int8.onnx",
        size: 11_845_274,
        sha256: "0222a86147299d4dee90edf95b6d13827edb42ad8b7c9cf0b2582f030937c0b5",
    },
    ModelFile {
        name: "joiner.int8.onnx",
        repo: ASR,
        remote: "joiner.int8.onnx",
        size: 6_355_277,
        sha256: "cbd02f3696e9944970111fb439d9c3fd365a80374565f13f2b9c7007d253fc98",
    },
    ModelFile {
        name: "tokens.txt",
        repo: ASR,
        remote: "tokens.txt",
        size: 93_939,
        sha256: "d58544679ea4bc6ac563d1f545eb7d474bd6cfa467f0a6e2c1dc1c7d37e3c35d",
    },
];

pub const DIARIZER_FILES: &[ModelFile] = &[
    ModelFile {
        name: "segmentation.onnx",
        repo: "csukuangfj/sherpa-onnx-pyannote-segmentation-3-0",
        remote: "model.onnx",
        size: 5_992_913,
        sha256: "220ad67ca923bef2fa91f2390c786097bf305bceb5e261d4af67b38e938e1079",
    },
    ModelFile {
        name: "embedding.onnx",
        repo: "csukuangfj/speaker-embedding-models",
        remote: "wespeaker_en_voxceleb_resnet34_LM.onnx",
        size: 26_530_589,
        sha256: "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b",
    },
];

pub const VAD_FILES: &[ModelFile] = &[ModelFile {
    name: "silero_vad_v5.onnx",
    repo: "csukuangfj/vad",
    remote: "silero_vad_v5.onnx",
    size: 2_313_101,
    sha256: "6b99cbfd39246b6706f98ec13c7c50c6b299181f2474fa05cbc8046acc274396",
}];

pub const ROLES: [&str; 3] = ["asr", "diarizer", "vad"];

pub fn files(role: &str) -> Option<&'static [ModelFile]> {
    match role {
        "asr" => Some(ASR_FILES),
        "diarizer" => Some(DIARIZER_FILES),
        "vad" => Some(VAD_FILES),
        _ => None,
    }
}

/// `<datos>/models/sherpa`. Con `ACTA_DATA_DIR` (pruebas) va con el resto de
/// datos; `ACTA_MODELS_DIR` manda sobre los dos.
pub fn default_root() -> PathBuf {
    let var = |k| std::env::var_os(k).filter(|v| !v.is_empty()).map(PathBuf::from);
    if let Some(dir) = var("ACTA_MODELS_DIR") {
        return dir;
    }
    let data = var("ACTA_DATA_DIR").or_else(|| dirs::data_dir().map(|d| d.join("acta")));
    data.unwrap_or_else(std::env::temp_dir).join("models").join("sherpa")
}

pub fn path(root: &Path, role: &str, file: &str) -> PathBuf {
    root.join(role).join(file)
}

/// Lo que falta: ficheros que no están o no tienen su tamaño exacto. El hash
/// se comprueba al descargar, antes de darles su nombre definitivo.
pub fn missing(root: &Path, role: &str) -> Vec<&'static ModelFile> {
    let on_disk = |f: &&ModelFile| std::fs::metadata(path(root, role, f.name)).map(|m| m.len()).ok() == Some(f.size);
    files(role).unwrap_or_default().iter().filter(|f| !on_disk(f)).collect()
}

pub fn status(root: &Path) -> Vec<ModelStatusWire> {
    ROLES
        .iter()
        .map(|role| {
            let bytes: u64 = files(role)
                .unwrap_or_default()
                .iter()
                .filter_map(|f| std::fs::metadata(path(root, role, f.name)).ok())
                .map(|m| m.len())
                .sum();
            ModelStatusWire {
                name: (*role).into(),
                downloaded: missing(root, role).is_empty(),
                bytes: (bytes > 0).then_some(bytes),
            }
        })
        .collect()
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_half_downloaded_model_is_not_ready() {
        let dir = tempfile::tempdir().unwrap();
        assert!(status(dir.path()).iter().all(|m| !m.downloaded && m.bytes.is_none()));
        let vad = path(dir.path(), "vad", VAD_FILES[0].name);
        std::fs::create_dir_all(vad.parent().unwrap()).unwrap();
        std::fs::write(&vad, [0; 10]).unwrap();
        assert_eq!(missing(dir.path(), "vad").len(), 1);
        std::fs::File::create(&vad).unwrap().set_len(VAD_FILES[0].size).unwrap();
        let vad = status(dir.path()).into_iter().find(|m| m.name == "vad").unwrap();
        assert!(vad.downloaded);
        assert_eq!(vad.bytes, Some(VAD_FILES[0].size));
    }

    #[test]
    fn every_file_has_a_real_checksum() {
        for f in ROLES.iter().flat_map(|r| files(r).unwrap()) {
            assert!(f.sha256.len() == 64 && f.sha256.chars().all(|c| c.is_ascii_hexdigit()), "{}", f.name);
        }
        assert!(files("nope").is_none());
    }
}
