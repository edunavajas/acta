//! Apps instaladas, según sus ficheros `.desktop`.

use crate::processes;
use acta_sidecar_kit::matching;
use acta_sidecar_kit::wire::InstalledAppWire;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

#[derive(Debug, Clone, PartialEq, Eq)]
struct Entry {
    id: String,
    name: String,
    binary: String,
    icon: String,
    path: PathBuf,
}

/// `$XDG_DATA_HOME`, `$XDG_DATA_DIRS` y lo que exportan Flatpak y Snap.
fn data_dirs() -> Vec<PathBuf> {
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|v| !v.is_empty());
    let mut out: Vec<PathBuf> = dirs::data_dir().into_iter().collect();
    out.extend(dirs::data_dir().map(|d| d.join("flatpak/exports/share")));
    out.extend(system.as_deref().unwrap_or("/usr/local/share:/usr/share").split(':').map(PathBuf::from));
    out.extend(["/var/lib/flatpak/exports/share", "/var/lib/snapd/desktop"].map(PathBuf::from));
    let mut seen = HashSet::new();
    out.retain(|d| seen.insert(d.clone()));
    out
}

/// Programa que lanza una línea `Exec`, sin `env VAR=x` ni argumentos. En
/// Flatpak es el `--command`.
fn binary(exec: &str) -> String {
    let words: Vec<&str> = exec.split_whitespace().map(|w| w.trim_matches('"')).collect();
    let flatpak = words.iter().find_map(|w| w.strip_prefix("--command="));
    let program = words.iter().find(|w| **w != "env" && !w.contains('=')).copied();
    flatpak.or(program).unwrap_or_default().rsplit('/').next().unwrap_or_default().to_owned()
}

fn parse(id: &str, path: &Path, text: &str, language: &str) -> Option<Entry> {
    let mut fields: BTreeMap<&str, &str> = BTreeMap::new();
    let main = text.lines().skip_while(|l| l.trim() != "[Desktop Entry]").skip(1).take_while(|l| !l.starts_with('['));
    for (key, value) in main.filter_map(|l| l.split_once('=')) {
        fields.entry(key.trim()).or_insert(value.trim());
    }
    let hidden = ["NoDisplay", "Hidden"].iter().any(|k| fields.get(k) == Some(&"true"));
    if hidden || fields.get("Type") != Some(&"Application") {
        return None;
    }
    let localized = format!("Name[{language}]");
    Some(Entry {
        id: id.to_owned(),
        name: (*fields.get(localized.as_str()).or_else(|| fields.get("Name"))?).to_owned(),
        binary: binary(fields.get("Exec")?),
        icon: fields.get("Icon").copied().unwrap_or_default().to_owned(),
        path: path.to_owned(),
    })
}

pub fn languages() -> Vec<String> {
    let value = ["LANGUAGE", "LC_ALL", "LC_MESSAGES", "LANG"].iter().find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    let mut out: Vec<String> = Vec::new();
    for l in value.unwrap_or_default().split(':') {
        let tag = l.split(['.', '@']).next().unwrap_or_default().replace('_', "-");
        if !tag.is_empty() && tag != "C" && tag != "POSIX" && !out.contains(&tag) {
            out.push(tag);
        }
    }
    out
}

fn entries() -> Vec<Entry> {
    let language = languages().first().and_then(|l| l.split('-').next().map(str::to_owned)).unwrap_or_default();
    let mut out: BTreeMap<String, Entry> = BTreeMap::new();
    for dir in data_dirs() {
        for file in std::fs::read_dir(dir.join("applications")).into_iter().flatten().flatten() {
            let path = file.path();
            let Some(id) = path.file_name().and_then(|n| n.to_str()).and_then(|n| n.strip_suffix(".desktop")) else { continue };
            // Manda la primera carpeta, como en el menú del escritorio.
            if !out.contains_key(id)
                && let Some(e) = std::fs::read_to_string(&path).ok().and_then(|t| parse(id, &path, &t, &language))
            {
                out.insert(id.to_owned(), e);
            }
        }
    }
    out.into_values().collect()
}

/// Nombre visible de un ejecutable (`chrome` → «Google Chrome»).
pub fn name_of(program: &str) -> Option<String> {
    static ENTRIES: OnceLock<Vec<Entry>> = OnceLock::new();
    let names = [program.to_owned()];
    ENTRIES.get_or_init(entries).iter().find(|e| e.binary == program || matching::matches(&e.id, &names)).map(|e| e.name.clone())
}

fn icon_file(icon: &str) -> Option<PathBuf> {
    if icon.starts_with('/') {
        return Some(PathBuf::from(icon)).filter(|p| p.extension().is_some_and(|e| e == "png") && p.is_file());
    }
    let sizes = ["128x128", "256x256", "96x96", "64x64", "512x512", "48x48"];
    data_dirs().iter().find_map(|d| {
        sizes
            .iter()
            .map(|s| d.join(format!("icons/hicolor/{s}/apps/{icon}.png")))
            .chain([d.join(format!("pixmaps/{icon}.png"))])
            .find(|p| p.is_file())
    })
}

pub fn installed(icons_dir: &Path) -> std::io::Result<Vec<InstalledAppWire>> {
    std::fs::create_dir_all(icons_dir)?;
    let running: Vec<String> = processes::snapshot().0.into_values().map(|(_, exe)| exe).collect();
    Ok(entries()
        .into_iter()
        .map(|e| {
            // La interfaz solo puede leer iconos de la carpeta de datos de acta.
            let copy = icons_dir.join(format!("{}.png", e.id));
            let ready = copy.is_file() || icon_file(&e.icon).is_some_and(|from| std::fs::copy(from, &copy).is_ok());
            InstalledAppWire {
                running: running.contains(&e.binary) || matching::matches(&e.id, &running),
                name: e.name,
                path: e.path.to_string_lossy().into_owned(),
                icon_path: ready.then(|| copy.to_string_lossy().into_owned()),
                bundle_id: e.id,
            }
        })
        .collect())
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    const CHROME: &str = "# comentario\n[Desktop Entry]\nType=Application\nName=Google Chrome\nName[es]=Navegador Chrome\n\
        Exec=env A=1 /usr/bin/google-chrome-stable %U\nIcon=google-chrome\n[Desktop Action new]\nName=New Window\nExec=x\n";

    #[test]
    fn desktop_files_give_name_program_and_icon() {
        let e = parse("google-chrome", Path::new("/x"), CHROME, "es").unwrap();
        assert_eq!((e.name.as_str(), e.binary.as_str(), e.icon.as_str()), ("Navegador Chrome", "google-chrome-stable", "google-chrome"));
        assert_eq!(parse("google-chrome", Path::new("/x"), CHROME, "fr").unwrap().name, "Google Chrome");
        assert!(parse("x", Path::new("/x"), &CHROME.replace("Icon", "NoDisplay=true\nIcon"), "es").is_none());
        assert_eq!(binary("/usr/bin/flatpak run --branch=stable --command=teams-for-linux com.x @@u %U @@"), "teams-for-linux");
    }

    #[test]
    fn listing_installed_apps_copies_their_icons() {
        let dir = std::env::temp_dir().join(format!("acta-iconos-{}", std::process::id()));
        let apps = installed(&dir).unwrap();
        assert!(apps.iter().filter_map(|a| a.icon_path.as_ref()).all(|p| Path::new(p).starts_with(&dir)));
        std::fs::remove_dir_all(dir).unwrap();
    }
}
