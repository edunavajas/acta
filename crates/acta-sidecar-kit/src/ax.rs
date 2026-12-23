//! Foto del árbol de accesibilidad de una app como datos puros. Windows lo lee
//! con UI Automation y Linux con AT-SPI; los roles se traducen a los nombres de
//! macOS (`AXButton`, `AXList`...) para compartir las heurísticas de
//! [`crate::teams`]. Port de `AXSnapshot.swift`.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Topes de lectura: un árbol más grande se corta, no bloquea.
pub const MAX_NODES: usize = 4_000;
pub const MAX_DEPTH: usize = 60;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AxNode {
    pub role: String,
    pub title: Option<String>,
    pub desc: Option<String>,
    pub value: Option<String>,
    pub children: Vec<AxNode>,
}

impl AxNode {
    pub fn new(role: &str, title: &str) -> Self {
        Self { role: role.into(), title: (!title.is_empty()).then(|| title.to_owned()), ..Self::default() }
    }

    pub fn with(mut self, children: Vec<AxNode>) -> Self {
        self.children = children;
        self
    }

    /// Textos visibles (título, descripción y valor), sin vacíos.
    pub fn labels(&self) -> impl Iterator<Item = &str> {
        [&self.title, &self.desc, &self.value].into_iter().flatten().map(|s| s.trim()).filter(|s| !s.is_empty())
    }

    /// Recorrido en anchura, con la profundidad. Incluye el propio nodo.
    pub fn walk(&self) -> impl Iterator<Item = (&AxNode, usize)> {
        let mut queue = VecDeque::from([(self, 0)]);
        std::iter::from_fn(move || {
            let (n, d) = queue.pop_front()?;
            queue.extend(n.children.iter().map(|c| (c, d + 1)));
            Some((n, d))
        })
    }
}

/// Con `ACTA_AX_DUMP_DIR` se guarda la foto en JSON, para calibrar con un
/// Teams de verdad. Lleva nombres de personas: solo se escribe si se pide.
pub fn dump_if_requested(nodes: &[AxNode], tag: &str) {
    let Some(dir) = std::env::var_os("ACTA_AX_DUMP_DIR").filter(|d| !d.is_empty()) else { return };
    let path = std::path::Path::new(&dir).join(format!("ax-{tag}-{}.json", crate::protocol::now_unix_ms()));
    if let Ok(json) = serde_json::to_vec_pretty(nodes)
        && let Err(e) = std::fs::write(&path, json)
    {
        eprintln!("sidecar: no se pudo volcar {}: {e}", path.display());
    }
}
