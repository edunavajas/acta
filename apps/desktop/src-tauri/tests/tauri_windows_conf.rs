#![allow(clippy::unwrap_used, clippy::expect_used)]
//! La configuración de Windows debe fusionarse sin claves de macOS y con el
//! scope del asset protocol apuntando a la raíz de datos real.
//!
//! Es el equivalente en Windows de `tests/wave5.rs`, que fija el scope de
//! `tauri.conf.json` en macOS. Aquí no se puede comprobar la sustitución de
//! `$DATA` en ejecución, así que se fija el contrato tal y como está escrito:
//! `$DATA` lo resuelve Tauri a `dirs::data_dir()`, que es la misma función que
//! usa `system::data_root` para el layout de datos.

use serde_json::Value;

const WINDOWS_CONF: &str = include_str!("../tauri.windows.conf.json");
const LINUX_CONF: &str = include_str!("../tauri.linux.conf.json");

/// Claves de ventana que solo existen en macOS y que no deben reaparecer.
const MACOS_ONLY: [&str; 6] = [
    "titleBarStyle",
    "trafficLightPosition",
    "windowEffects",
    "hiddenTitle",
    "acceptFirstMouse",
    "visibleOnAllWorkspaces",
];

fn conf() -> Value {
    serde_json::from_str(WINDOWS_CONF).expect("tauri.windows.conf.json no es JSON válido")
}

#[test]
fn the_asset_protocol_scope_covers_the_data_dir() {
    let conf = conf();
    let scope = conf["app"]["security"]["assetProtocol"]["scope"]
        .as_array()
        .expect("falta app.security.assetProtocol.scope");
    assert_eq!(scope.len(), 1, "el scope se reemplaza entero: debe declararse completo");
    assert_eq!(scope[0].as_str(), Some("$DATA/acta/**"));
}

#[test]
fn the_windows_are_redeclared_whole_and_without_macos_keys() {
    let conf = conf();
    let windows = conf["app"]["windows"].as_array().expect("falta app.windows");
    // El merge es RFC 7396 y los arrays se reemplazan enteros: si esto se
    // quedara vacío, Windows se quedaría sin ventana principal ni overlay.
    assert_eq!(windows.len(), 2, "se esperan la ventana principal y el overlay");
    let labels: Vec<&str> = windows.iter().filter_map(|w| w["label"].as_str()).collect();
    assert_eq!(labels, ["main", "overlay"]);
    for window in windows {
        for key in MACOS_ONLY {
            assert!(window.get(key).is_none(), "`{key}` es de macOS y no va en la config de Windows");
        }
    }
}

#[test]
fn windows_ships_only_the_nsis_installer() {
    let conf = conf();
    let targets: Vec<&str> = conf["bundle"]["targets"]
        .as_array()
        .expect("falta bundle.targets")
        .iter()
        .filter_map(|t| t.as_str())
        .collect();
    assert_eq!(targets, ["nsis"]);
}

/// Sin ellas acta no se abre en un Windows recién instalado.
#[test]
fn the_installer_puts_the_visual_c_libraries_next_to_the_app() {
    let bundle: Value = serde_json::from_str(include_str!("../tauri.bundle.windows.conf.json")).expect("JSON válido");
    let resources = bundle["bundle"]["resources"].as_object().expect("falta bundle.resources");
    for dll in ["msvcp140.dll", "msvcp140_1.dll", "vcruntime140.dll", "vcruntime140_1.dll"] {
        assert_eq!(resources.get(&format!("windows-crt/{dll}")).and_then(Value::as_str), Some(dll), "falta {dll}");
    }
}

/// Linux comparte ventanas y scope con Windows: solo cambian los paquetes, que en
/// Windows un clic en la pastilla no quita el foco a la app de la reunión y que la
/// ventana principal nace oculta (al iniciar sesión se queda en la bandeja).
#[test]
fn linux_uses_the_same_windows_and_scope_with_its_own_packages() {
    let linux: Value = serde_json::from_str(LINUX_CONF).expect("tauri.linux.conf.json no es JSON válido");
    let mut windows = conf()["app"].clone();
    let focusable = windows["windows"][1].as_object_mut().expect("overlay").remove("focusable");
    assert_eq!(focusable, Some(Value::Bool(false)));
    let visible = windows["windows"][0].as_object_mut().expect("main").remove("visible");
    assert_eq!(visible, Some(Value::Bool(false)));
    assert_eq!(linux["app"], windows);
    assert_eq!(linux["bundle"]["targets"], serde_json::json!(["deb", "appimage"]));
    assert!(linux["bundle"]["linux"]["deb"]["depends"].to_string().contains("libpipewire-0.3-0"));
}
