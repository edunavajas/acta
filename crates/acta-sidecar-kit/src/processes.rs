//! Árbol de procesos: quién es la app detrás de un proceso con audio.
//!
//! Teams, Chrome o Zoom reproducen el sonido desde procesos auxiliares. Para
//! reconocerlos y grabarlos enteros se sube hasta el proceso principal: mientras
//! el padre sea el mismo ejecutable, o si el proceso es WebView2, que siempre
//! trabaja para otra app (así es el Teams nuevo en Windows).

use std::collections::HashMap;

const WEBVIEW: &str = "msedgewebview2.exe";
const MAX_CLIMB: usize = 16;

#[derive(Debug, Clone, Default)]
pub struct Processes(pub HashMap<u32, (u32, String)>);

impl Processes {
    pub fn exe(&self, pid: u32) -> Option<&str> {
        self.0.get(&pid).map(|(_, exe)| exe.as_str())
    }

    /// Proceso principal de la app a la que pertenece `pid`.
    pub fn root(&self, pid: u32) -> u32 {
        let mut current = pid;
        for _ in 0..MAX_CLIMB {
            let Some((parent, exe)) = self.0.get(&current) else { break };
            let Some((_, parent_exe)) = self.0.get(parent) else { break };
            if *parent == current || !(parent_exe.eq_ignore_ascii_case(exe) || exe.eq_ignore_ascii_case(WEBVIEW)) {
                break;
            }
            current = *parent;
        }
        current
    }

    /// Raíz común de varios PID. `None` si son apps distintas.
    pub fn common_root(&self, pids: &[i32]) -> Option<u32> {
        let mut roots = pids.iter().filter_map(|p| u32::try_from(*p).ok()).map(|p| self.root(p));
        let first = roots.next()?;
        roots.all(|r| r == first).then_some(first)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree() -> Processes {
        let p = |pid, parent, exe: &str| (pid, (parent, exe.to_owned()));
        Processes(HashMap::from([
            p(1, 0, "explorer.exe"),
            p(10, 1, "ms-teams.exe"),
            p(11, 10, "msedgewebview2.exe"),
            p(12, 11, "msedgewebview2.exe"),
            p(20, 1, "chrome.exe"),
            p(21, 20, "Chrome.exe"),
            p(30, 99, "zoom.exe"),
        ]))
    }

    #[test]
    fn helpers_belong_to_their_app() {
        let t = tree();
        assert_eq!(t.root(12), 10, "el audio del Teams nuevo sale de WebView2");
        assert_eq!(t.root(21), 20);
        assert_eq!(t.root(10), 10, "explorer lanza la app, pero no es la app");
        assert_eq!(t.root(30), 30, "el padre ya no existe");
        assert_eq!(t.exe(12), Some("msedgewebview2.exe"));
    }

    #[test]
    fn only_one_app_can_be_recorded_alone() {
        let t = tree();
        assert_eq!(t.common_root(&[11, 12, 10]), Some(10));
        assert_eq!(t.common_root(&[12, 21]), None);
        assert_eq!(t.common_root(&[]), None);
    }
}
