//! Árbol de accesibilidad por AT-SPI (D-Bus). Funciona igual en X11 y Wayland,
//! pero la app tiene que publicarlo: Chrome y Electron solo lo hacen si la
//! accesibilidad del escritorio está activada cuando arrancan.

use crate::processes;
use acta_sidecar_kit::ax::{AxNode, MAX_DEPTH};
use anyhow::Result;
use std::time::{Duration, Instant};
use zbus::blocking::{Connection, Proxy, connection::Builder};
use zbus::names::BusName;
use zbus::zvariant::OwnedObjectPath;

const ACCESSIBLE: &str = "org.a11y.atspi.Accessible";
/// Cada nodo son varias llamadas: se lee lo que quepa en este tiempo.
const BUDGET: Duration = Duration::from_millis(2_500);
const NODES: usize = 1_500;

fn role(name: &str) -> &'static str {
    match name {
        "push button" | "button" => "AXButton",
        "check box" => "AXCheckBox",
        "toggle button" => "AXToggle",
        "push button menu" => "AXMenuButton",
        "list" | "list box" => "AXList",
        "tree" => "AXOutline",
        "table" | "tree table" => "AXTable",
        "list item" | "tree item" | "table row" | "table cell" => "AXRow",
        "label" | "static" | "text" | "paragraph" => "AXStaticText",
        "frame" | "window" | "dialog" => "AXWindow",
        "document web" => "AXWebArea",
        "panel" | "section" | "filler" | "grouping" => "AXGroup",
        _ => "AXUnknown",
    }
}

type Reference = (String, OwnedObjectPath);

struct Reader {
    bus: Connection,
    deadline: Instant,
    left: usize,
}

fn status(session: &Connection) -> zbus::Result<Proxy<'static>> {
    Proxy::new(session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Status")
}

/// ¿Está activada la accesibilidad del escritorio?
pub fn enabled() -> Result<bool> {
    Ok(status(&Connection::session()?)?.get_property("IsEnabled")?)
}

pub fn enable() -> Result<()> {
    status(&Connection::session()?)?.set_property("IsEnabled", true).map_err(zbus::Error::from)?;
    Ok(())
}

impl Reader {
    fn connect() -> Result<Self> {
        let session = Connection::session()?;
        let address: String = Proxy::new(&session, "org.a11y.Bus", "/org/a11y/bus", "org.a11y.Bus")?.call("GetAddress", &())?;
        let bus = Builder::address(address.as_str())?.method_timeout(Duration::from_millis(800)).build()?;
        Ok(Self { bus, deadline: Instant::now() + BUDGET, left: NODES })
    }

    fn proxy(&self, r: &Reference) -> zbus::Result<Proxy<'static>> {
        Proxy::new(&self.bus, r.0.clone(), r.1.clone(), ACCESSIBLE)
    }

    fn children(&self, r: &Reference) -> Vec<Reference> {
        self.proxy(r).and_then(|p| p.call("GetChildren", &())).unwrap_or_default()
    }

    fn pid(&self, name: &str) -> Option<u32> {
        let dbus = zbus::blocking::fdo::DBusProxy::new(&self.bus).ok()?;
        dbus.get_connection_unix_process_id(BusName::try_from(name.to_owned()).ok()?).ok()
    }

    /// Las ventanas de la app a la que pertenece `pid`.
    fn windows(&self, pid: i32) -> Vec<Reference> {
        let Ok(root) = OwnedObjectPath::try_from("/org/a11y/atspi/accessible/root") else { return vec![] };
        let processes = processes::snapshot();
        let wanted = processes.root(pid.cast_unsigned());
        self.children(&("org.a11y.atspi.Registry".into(), root))
            .iter()
            .filter(|app| self.pid(&app.0).is_some_and(|p| processes.root(p) == wanted))
            .flat_map(|app| self.children(app))
            .collect()
    }

    fn read(&mut self, r: &Reference, depth: usize) -> AxNode {
        self.left = self.left.saturating_sub(1);
        let Ok(proxy) = self.proxy(r) else { return AxNode::default() };
        let text = |property: &str| proxy.get_property::<String>(property).ok().filter(|s| !s.trim().is_empty());
        let mut node = AxNode {
            role: proxy.call::<_, _, String>("GetRoleName", &()).map_or("AXUnknown", |n: String| role(&n)).into(),
            title: text("Name"),
            desc: text("Description"),
            ..AxNode::default()
        };
        if depth < MAX_DEPTH {
            for child in self.children(r) {
                if self.left == 0 || Instant::now() > self.deadline {
                    break;
                }
                node.children.push(self.read(&child, depth + 1));
            }
        }
        node
    }
}

pub fn trees(pid: i32) -> Result<Vec<AxNode>> {
    let mut reader = Reader::connect()?;
    let windows = reader.windows(pid);
    Ok(windows.iter().map(|w| reader.read(w, 0)).collect())
}

/// Solo los títulos: en Wayland es la única forma de saberlos.
pub fn titles(pid: i32) -> Vec<String> {
    let Ok(reader) = Reader::connect() else { return vec![] };
    let name = |r: &Reference| reader.proxy(r).ok()?.get_property::<String>("Name").ok().filter(|n| !n.is_empty());
    reader.windows(pid).iter().filter_map(name).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roles_get_the_names_the_heuristics_expect() {
        assert_eq!(["push button", "list", "frame", "otro"].map(role), ["AXButton", "AXList", "AXWindow", "AXUnknown"]);
    }
}
