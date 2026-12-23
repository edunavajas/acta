//! Foto de los procesos en marcha, desde `/proc`.

pub use acta_sidecar_kit::processes::Processes;
use std::collections::HashMap;
use std::fs;

/// PID del padre: el segundo campo tras el nombre, que va entre paréntesis y
/// puede llevar espacios y más paréntesis.
fn parent(stat: &str) -> Option<u32> {
    stat.rsplit_once(')')?.1.split_whitespace().nth(1)?.parse().ok()
}

fn executable(pid: u32) -> Option<String> {
    let base = |s: &str| s.rsplit('/').next().unwrap_or(s).trim_end_matches(" (deleted)").to_owned();
    fs::read_link(format!("/proc/{pid}/exe"))
        .map(|p| base(&p.to_string_lossy()))
        // Procesos de otra cuenta: su nombre corto.
        .or_else(|_| fs::read_to_string(format!("/proc/{pid}/comm")).map(|c| c.trim().to_owned()))
        .ok()
        .filter(|e| !e.is_empty())
}

pub fn snapshot() -> Processes {
    let mut out = HashMap::new();
    for entry in fs::read_dir("/proc").into_iter().flatten().flatten() {
        let Some(pid) = entry.file_name().to_str().and_then(|n| n.parse::<u32>().ok()) else { continue };
        let stat = fs::read_to_string(format!("/proc/{pid}/stat")).unwrap_or_default();
        if let (Some(parent), Some(exe)) = (parent(&stat), executable(pid)) {
            out.insert(pid, (parent, exe));
        }
    }
    Processes(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_with_parentheses_do_not_confuse_the_parent() {
        assert_eq!(parent("42 (Web Content (x)) S 7 42 42 0"), Some(7));
        assert_eq!(parent("basura"), None);
    }

    #[test]
    fn this_test_is_a_running_process() {
        assert!(snapshot().exe(std::process::id()).is_some_and(|e| e.starts_with("acta_linux")));
    }
}
