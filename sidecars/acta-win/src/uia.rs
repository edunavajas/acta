//! Árbol de accesibilidad con UI Automation. Se pide entero en una sola
//! llamada (`CacheRequest`): nodo a nodo, cada lectura cruza de proceso.
#![allow(unsafe_code)]

use crate::capture::init_com;
use acta_sidecar_kit::ax::{AxNode, MAX_DEPTH, MAX_NODES};
use anyhow::Result;
use windows::Win32::Foundation::HWND;
use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance};
use windows::Win32::UI::Accessibility::{
    CUIAutomation8, IUIAutomation2, IUIAutomationElement, TreeScope_Subtree, UIA_ButtonControlTypeId, UIA_CONTROLTYPE_ID,
    UIA_CheckBoxControlTypeId, UIA_ControlTypePropertyId, UIA_DataGridControlTypeId, UIA_DataItemControlTypeId,
    UIA_DocumentControlTypeId, UIA_GroupControlTypeId, UIA_HelpTextPropertyId, UIA_ListControlTypeId, UIA_ListItemControlTypeId,
    UIA_NamePropertyId, UIA_SplitButtonControlTypeId, UIA_TableControlTypeId, UIA_TextControlTypeId, UIA_TreeControlTypeId,
    UIA_TreeItemControlTypeId, UIA_WindowControlTypeId,
};
use windows::core::BSTR;

/// Una app colgada no puede colgar el sidecar.
const TIMEOUT_MS: u32 = 3_000;

#[allow(non_upper_case_globals)]
fn role(kind: UIA_CONTROLTYPE_ID) -> &'static str {
    match kind {
        UIA_ButtonControlTypeId => "AXButton",
        UIA_CheckBoxControlTypeId => "AXCheckBox",
        UIA_SplitButtonControlTypeId => "AXMenuButton",
        UIA_ListControlTypeId => "AXList",
        UIA_TreeControlTypeId => "AXOutline",
        UIA_TableControlTypeId | UIA_DataGridControlTypeId => "AXTable",
        UIA_ListItemControlTypeId | UIA_TreeItemControlTypeId | UIA_DataItemControlTypeId => "AXRow",
        UIA_TextControlTypeId => "AXStaticText",
        UIA_GroupControlTypeId => "AXGroup",
        UIA_WindowControlTypeId => "AXWindow",
        UIA_DocumentControlTypeId => "AXWebArea",
        _ => "AXUnknown",
    }
}

fn text(value: windows::core::Result<BSTR>) -> Option<String> {
    value.ok().map(|s| s.to_string()).filter(|s| !s.trim().is_empty())
}

fn convert(element: &IUIAutomationElement, depth: usize, left: &mut usize) -> AxNode {
    *left = left.saturating_sub(1);
    // SAFETY: propiedades ya descargadas en la caché de este elemento.
    unsafe {
        let mut node = AxNode {
            role: element.CachedControlType().map_or("AXUnknown", role).into(),
            title: text(element.CachedName()),
            desc: text(element.CachedHelpText()),
            ..AxNode::default()
        };
        if depth < MAX_DEPTH
            && let Ok(children) = element.GetCachedChildren()
        {
            for i in 0..children.Length().unwrap_or(0) {
                if *left == 0 {
                    break;
                }
                if let Ok(child) = children.GetElement(i) {
                    node.children.push(convert(&child, depth + 1, left));
                }
            }
        }
        node
    }
}

/// Un árbol por ventana.
pub fn trees(windows: &[HWND]) -> Result<Vec<AxNode>> {
    let _com = init_com()?;
    // SAFETY: COM iniciado en este hilo; los HWND se validan dentro de UIA, que
    // devuelve error si la ventana ya no existe.
    unsafe {
        let automation: IUIAutomation2 = CoCreateInstance(&CUIAutomation8, None, CLSCTX_INPROC_SERVER)?;
        automation.SetConnectionTimeout(TIMEOUT_MS)?;
        automation.SetTransactionTimeout(TIMEOUT_MS)?;
        let cache = automation.CreateCacheRequest()?;
        for property in [UIA_NamePropertyId, UIA_ControlTypePropertyId, UIA_HelpTextPropertyId] {
            cache.AddProperty(property)?;
        }
        cache.SetTreeScope(TreeScope_Subtree)?;
        cache.SetTreeFilter(&automation.ControlViewCondition()?)?;
        let mut left = MAX_NODES;
        Ok(windows
            .iter()
            .filter_map(|w| automation.ElementFromHandleBuildCache(*w, &cache).ok())
            .map(|e| {
                let mut node = convert(&e, 0, &mut left);
                node.role = "AXWindow".into();
                node
            })
            .collect())
    }
}
