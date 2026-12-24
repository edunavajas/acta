//! Teams por accesibilidad: ventana de reunión, roster, hablante activo y
//! presentador. Port de `TeamsAccessibility.swift`: mismas etiquetas (inglés y
//! castellano) y mismas reglas. Si nada encaja no se emite nada, nunca error.

use crate::ax::AxNode;
use regex::Regex;
use std::collections::BTreeSet;
use std::sync::LazyLock;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RosterEntry {
    pub name: String,
    pub is_self: bool,
    pub muted: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TeamsReading {
    pub window_title: Option<String>,
    pub is_meeting: bool,
    pub roster: Vec<RosterEntry>,
    pub active: Vec<String>,
    /// `None` = no se sabe; `""` = presenta la propia persona.
    pub presenter: Option<String>,
    pub sharing: Option<bool>,
}

const LEAVE: &[&str] = &["leave", "hang up", "end call", "salir", "abandonar", "colgar", "finalizar llamada", "finalizar reunión"];
const CONTROLS: &[&str] = &[
    "mute", "unmute", "silenciar", "activar micrófono", "desactivar micrófono", "camera", "cámara", "share", "compartir",
];
const ROSTER: &[&str] = &[
    "participants", "participantes", "people", "personas", "in this meeting", "en esta reunión", "in the meeting",
    "en la reunión", "attendees", "asistentes",
];
const SELF: &[&str] = &["(you)", "(tú)", "(tu)", "(yo)", "(me)", "(usted)"];
const MUTED: &[&str] = &[
    "muted", "mic off", "microphone off", "silenciado", "silenciada", "micrófono desactivado", "micro desactivado",
];
const UNMUTED: &[&str] = &["unmuted", "mic on", "micrófono activado"];
const SELF_PRESENTING: &[&str] = &[
    "you're presenting", "you are presenting", "estás presentando", "está presentando su pantalla", "stop presenting",
    "dejar de presentar", "detener la presentación",
];
const NOISE: &[&str] = &[
    "(guest)", "(invitado)", "(invitada)", "(external)", "(externo)", "(organizer)", "(organizador)", "(organizadora)",
    "(unverified)",
];
const NOT_NAMES: &[&str] = &["more options", "más opciones", "video", "vídeo", "chat", "raise", "levantar"];
const LISTS: &[&str] = &["AXList", "AXOutline", "AXTable"];

fn patterns(list: &[&str]) -> Vec<Regex> {
    list.iter().filter_map(|p| Regex::new(&format!("(?i){p}")).ok()).collect()
}

static SPEAKING: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    patterns(&[
        r"^(.+?),?\s+(?:is\s+)?speaking\b",
        r"^(.+?),?\s+(?:está\s+)?hablando\b",
        r"^speaking:?\s+(.+)$",
        r"^hablando:?\s+(.+)$",
    ])
});
static PRESENTING: LazyLock<Vec<Regex>> =
    LazyLock::new(|| patterns(&[r"^(.+?)\s+is\s+(?:presenting|sharing)", r"^(.+?)\s+está\s+(?:presentando|compartiendo)"]));

fn first_match(list: &[Regex], text: &str) -> Option<String> {
    list.iter().find_map(|re| Some(re.captures(text)?.get(1)?.as_str().to_owned()))
}

fn is_leave_button(n: &AxNode) -> bool {
    matches!(n.role.as_str(), "AXButton" | "AXMenuButton")
        && n.labels().any(|l| {
            let s = l.to_lowercase();
            LEAVE.iter().any(|w| s == *w || s.starts_with(&format!("{w} ")) || s.starts_with(&format!("{w}(")))
        })
}

/// Ventana de llamada: tiene botón de colgar, o al menos dos controles.
pub fn is_meeting_window(window: &AxNode) -> bool {
    if window.walk().any(|(n, _)| is_leave_button(n)) {
        return true;
    }
    let mut seen: BTreeSet<String> = BTreeSet::new();
    for (n, _) in window.walk() {
        if !matches!(n.role.as_str(), "AXButton" | "AXCheckBox" | "AXToggle") {
            continue;
        }
        for l in n.labels() {
            let s = l.to_lowercase();
            seen.extend(CONTROLS.iter().filter(|c| s.starts_with(**c)).map(|c| (*c).to_owned()));
        }
    }
    seen.len() >= 2
}

/// Quita `marker` (en minúsculas) de `s` sin distinguir mayúsculas.
fn strip_marker(s: &str, marker: &str) -> String {
    match Regex::new(&format!("(?i){}", regex::escape(marker))) {
        Ok(re) => re.replacen(s, 1, "").into_owned(),
        Err(_) => s.to_owned(),
    }
}

/// «Ana García (Guest), Muted» → «Ana García».
pub fn clean_name(raw: &str) -> Option<String> {
    let mut s = raw.split(',').next().unwrap_or(raw).to_owned();
    for marker in SELF.iter().chain(NOISE) {
        s = strip_marker(&s, marker);
    }
    let s = s.trim_matches(|c: char| c.is_whitespace() || (!c.is_alphanumeric())).to_owned();
    if !(2..=80).contains(&s.chars().count()) {
        return None;
    }
    let low = s.to_lowercase();
    let banned = LEAVE.iter().chain(CONTROLS).chain(ROSTER).chain(NOT_NAMES).any(|b| low == *b);
    (!banned).then_some(s)
}

fn muted(label: &str) -> Option<bool> {
    let s = label.to_lowercase();
    if UNMUTED.iter().any(|m| s.contains(m)) {
        return Some(false);
    }
    MUTED.iter().any(|m| s.contains(m)).then_some(true)
}

fn is_roster_container(n: &AxNode) -> bool {
    n.labels().any(|l| {
        let s = l.to_lowercase();
        ROSTER.iter().any(|w| {
            s == *w
                || s.starts_with(&format!("{w} ("))
                || (s.starts_with(&format!("{w} ")) && s.chars().count() < w.chars().count() + 6)
        })
    })
}

fn roster(root: &AxNode) -> Vec<RosterEntry> {
    let mut out: Vec<RosterEntry> = Vec::new();
    let containers = root
        .walk()
        .map(|(n, _)| n)
        .filter(|n| is_roster_container(n) && (LISTS.contains(&n.role.as_str()) || n.role == "AXGroup"));
    for container in containers {
        // Un contenedor anidado no es una fila: lo recoge su propia visita.
        for row in container.children.iter().filter(|r| !is_roster_container(r) && !LISTS.contains(&r.role.as_str())) {
            let name = row
                .walk()
                .take_while(|(_, d)| *d <= 4)
                .find_map(|(n, _)| n.labels().find_map(clean_name));
            let Some(name) = name else { continue };
            if out.iter().any(|e| e.name.to_lowercase() == name.to_lowercase()) {
                continue;
            }
            let labels: Vec<String> =
                row.labels().chain(row.children.iter().flat_map(|c| c.labels())).map(str::to_lowercase).collect();
            out.push(RosterEntry {
                name,
                is_self: labels.iter().any(|l| SELF.iter().any(|m| l.contains(m))),
                muted: labels.iter().find_map(|l| muted(l)),
            });
        }
    }
    out
}

fn active_speakers(root: &AxNode) -> Vec<String> {
    let mut names: Vec<String> = Vec::new();
    for (n, _) in root.walk() {
        for l in n.labels() {
            if let Some(name) = first_match(&SPEAKING, l).and_then(|r| clean_name(&r))
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
    }
    names
}

fn presenter(root: &AxNode) -> Option<String> {
    root.walk().find_map(|(n, _)| {
        n.labels().find_map(|l| {
            let s = l.to_lowercase();
            if SELF_PRESENTING.iter().any(|p| s.contains(p)) {
                return Some(String::new());
            }
            first_match(&PRESENTING, l).and_then(|r| clean_name(&r))
        })
    })
}

pub fn read(windows: &[AxNode]) -> TeamsReading {
    let Some(w) = windows.iter().find(|w| is_meeting_window(w)) else { return TeamsReading::default() };
    let presenter = presenter(w);
    TeamsReading {
        window_title: w.title.clone(),
        is_meeting: true,
        // El panel de participantes puede estar en otra ventana.
        roster: windows.iter().map(roster).find(|r| !r.is_empty()).unwrap_or_default(),
        active: active_speakers(w),
        sharing: presenter.as_ref().map(|_| true),
        presenter,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn meeting() -> AxNode {
        AxNode::new("AXWindow", "Weekly | Microsoft Teams").with(vec![
            AxNode::new("AXButton", "Leave (Ctrl+Shift+H)"),
            AxNode::new("AXGroup", "Ana García is presenting"),
            AxNode::new("AXGroup", "Luis Pérez, speaking"),
            AxNode::new("AXGroup", "Participants").with(vec![AxNode::new("AXList", "In this meeting (3)").with(vec![
                AxNode::new("AXRow", "Ana García (Organizer), Unmuted"),
                AxNode::new("AXRow", "").with(vec![AxNode::new("AXStaticText", "Luis Pérez (Guest)"), AxNode::new("AXImage", "Muted")]),
                AxNode::new("AXRow", "Edu Navajas (You), Muted"),
            ])]),
        ])
    }

    #[test]
    fn reads_roster_speaker_and_presenter() {
        let r = read(&[AxNode::new("AXWindow", "Chat"), meeting()]);
        assert!(r.is_meeting);
        assert_eq!(r.window_title.as_deref(), Some("Weekly | Microsoft Teams"));
        assert_eq!(r.active, ["Luis Pérez"]);
        assert_eq!(r.presenter.as_deref(), Some("Ana García"));
        assert_eq!(r.sharing, Some(true));
        let entry = |name: &str, is_self, muted| RosterEntry { name: name.into(), is_self, muted };
        assert_eq!(
            r.roster,
            [entry("Ana García", false, Some(false)), entry("Luis Pérez", false, Some(true)), entry("Edu Navajas", true, Some(true))]
        );
    }

    #[test]
    fn spanish_labels_work_and_a_chat_window_is_not_a_meeting() {
        let w = AxNode::new("AXWindow", "Reunión").with(vec![
            AxNode::new("AXButton", "Salir"),
            AxNode::new("AXGroup", "Marta Ruiz está hablando"),
            AxNode::new("AXGroup", "Estás presentando"),
        ]);
        let r = read(&[w]);
        assert_eq!(r.active, ["Marta Ruiz"]);
        assert_eq!(r.presenter.as_deref(), Some(""), "presenta la propia persona");
        let chat = AxNode::new("AXWindow", "Chat").with(vec![AxNode::new("AXButton", "Enviar"), AxNode::new("AXButton", "Compartir")]);
        assert_eq!(read(&[chat]), TeamsReading::default());
    }

    #[test]
    fn two_call_controls_are_enough_without_a_leave_button() {
        let w = AxNode::new("AXWindow", "x").with(vec![AxNode::new("AXToggle", "Mute"), AxNode::new("AXButton", "Camera")]);
        assert!(is_meeting_window(&w));
    }
}
