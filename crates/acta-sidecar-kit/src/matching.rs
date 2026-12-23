//! ¿Este proceso es la app de la regla? En macOS manda el bundle id. En Windows
//! la regla lleva el ejecutable (`ms-teams.exe`) y en Linux el identificador de
//! su fichero `.desktop` (`google-chrome`), que no siempre se llama como el
//! ejecutable que usa el audio (`chrome`).

/// Identificador de `.desktop` o paquete → ejecutables con los que suena.
const LINUX_ALIASES: &[(&str, &[&str])] = &[
    ("google-chrome", &["chrome", "google-chrome-stable"]),
    ("com.google.chrome", &["chrome"]),
    ("chromium", &["chromium-browser", "chromium"]),
    ("org.chromium.chromium", &["chromium", "chrome"]),
    ("microsoft-edge", &["msedge", "microsoft-edge-stable"]),
    ("com.microsoft.edge", &["msedge"]),
    ("brave-browser", &["brave"]),
    ("com.brave.browser", &["brave"]),
    ("firefox", &["firefox-bin", "firefox-esr"]),
    ("firefox_firefox", &["firefox"]),
    ("org.mozilla.firefox", &["firefox", "firefox-bin"]),
    ("com.github.ismaelmartinez.teams_for_linux", &["teams-for-linux"]),
    ("us.zoom.zoom", &["zoom", "zoom.real"]),
    ("com.slack.slack", &["slack"]),
];

/// Apps de dictado: usan el micro todo el día y nunca son una reunión.
const DICTATION: &[&str] = &["typeless", "wispr", "superwhisper", "orca", "macwhisper"];

pub fn normalize(id: &str) -> String {
    let id = id.rsplit(['/', '\\']).next().unwrap_or(id).to_lowercase();
    id.strip_suffix(".exe").or_else(|| id.strip_suffix(".desktop")).unwrap_or(&id).to_owned()
}

pub fn matches(rule: &str, names: &[String]) -> bool {
    let rule = normalize(rule);
    if rule.is_empty() {
        return false;
    }
    let aliases = LINUX_ALIASES.iter().find(|(id, _)| *id == rule).map_or(&[][..], |(_, a)| a);
    names.iter().map(|n| normalize(n)).any(|n| n == rule || aliases.contains(&n.as_str()))
}

pub fn is_dictation(id: &str) -> bool {
    let id = normalize(id);
    DICTATION.iter().any(|d| id.split(['-', '_', '.', ' ']).any(|part| part == *d))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(n: &[&str]) -> Vec<String> {
        n.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn windows_rules_are_executables_without_case() {
        assert!(matches("ms-teams.exe", &names(&[r"C:\Program Files\WindowsApps\MS-Teams.EXE"])));
        assert!(!matches("ms-teams.exe", &names(&["msedgewebview2.exe"])));
        assert!(matches("ms-teams.exe", &names(&["msedgewebview2.exe", "ms-teams.exe"])), "un proceso hijo de Teams");
    }

    #[test]
    fn linux_desktop_ids_match_the_binary_that_makes_the_sound() {
        assert!(matches("google-chrome", &names(&["chrome"])));
        assert!(matches("org.mozilla.firefox", &names(&["/usr/lib/firefox/firefox"])));
        assert!(matches("com.github.IsmaelMartinez.teams_for_linux.desktop", &names(&["teams-for-linux"])));
        assert!(!matches("google-chrome", &names(&["code"])));
        assert!(!matches("", &names(&[""])));
    }

    #[test]
    fn dictation_apps_never_count() {
        assert!(is_dictation("Typeless.exe"));
        assert!(is_dictation("wispr-flow"));
        assert!(!is_dictation("workforce.exe"), "«orca» dentro de otra palabra no cuenta");
        assert!(!is_dictation("ms-teams.exe"));
    }
}
