// Robot de interfaz: lee y pulsa lo que se ve en una app por Accesibilidad.
//   ax dump <pid> | ax press <pid> <texto> | ax type <pid> <etiqueta> <texto>
import AppKit
import ApplicationServices

let a = CommandLine.arguments
let app = AXUIElementCreateApplication(pid_t(a[2])!)
AXUIElementSetMessagingTimeout(app, 3)
AXUIElementSetAttributeValue(app, "AXManualAccessibility" as CFString, kCFBooleanTrue)
AXUIElementSetAttributeValue(app, "AXEnhancedUserInterface" as CFString, kCFBooleanTrue)

func get(_ e: AXUIElement, _ k: String) -> AnyObject? {
    var v: CFTypeRef?
    return AXUIElementCopyAttributeValue(e, k as CFString, &v) == .success ? v : nil
}
func str(_ e: AXUIElement, _ k: String) -> String { (get(e, k) as? String)?.replacingOccurrences(of: "\n", with: " ") ?? "" }
func kids(_ e: AXUIElement) -> [AXUIElement] { (get(e, "AXChildren") as? [AXUIElement]) ?? [] }
func texts(_ e: AXUIElement) -> [String] { ["AXTitle", "AXDescription", "AXValue", "AXPlaceholderValue", "AXHelp"].map { str(e, $0) }.filter { !$0.isEmpty } }

var budget = 20000
func walk(_ e: AXUIElement, _ depth: Int, _ f: (AXUIElement, Int) -> Bool) -> Bool {
    budget -= 1
    if budget < 0 || depth > 80 { return false }
    if f(e, depth) { return true }
    for k in kids(e) where walk(k, depth + 1, f) { return true }
    return false
}
func inner(_ e: AXUIElement) -> String {
    var out: [String] = []
    _ = walk(e, 60) { n, _ in out += texts(n); return false }
    return out.joined(separator: " ")
}
let roots = (get(app, "AXWindows") as? [AXUIElement]) ?? []
let clickable: Set<String> = ["AXButton", "AXMenuItem", "AXRadioButton", "AXTab", "AXLink", "AXCheckBox", "AXMenuButton", "AXPopUpButton"]

switch a[1] {
case "dump":
    for w in roots { _ = walk(w, 0) { e, _ in let t = texts(e); if !t.isEmpty { print(str(e, "AXRole") + "\t" + t.joined(separator: " | ")) }; return false } }
case "press":
    var exact: AXUIElement?, loose: AXUIElement?
    for w in roots {
        _ = walk(w, 0) { e, _ in
            guard clickable.contains(str(e, "AXRole")) else { return false }
            let t = inner(e)
            if texts(e).contains(a[3]) || t == a[3] { exact = exact ?? e }
            if t.contains(a[3]) { loose = loose ?? e }
            return exact != nil
        }
    }
    guard let e = exact ?? loose else { print("NO ENCONTRADO \(a[3])"); exit(2) }
    let r = AXUIElementPerformAction(e, "AXPress" as CFString)
    print("pulsado \(a[3]) \(r.rawValue)")
    exit(r == .success ? 0 : 3)
case "type":
    var f: AXUIElement?
    for w in roots { _ = walk(w, 0) { e, _ in
        guard ["AXTextArea", "AXTextField"].contains(str(e, "AXRole")), texts(e).joined(separator: " ").contains(a[3]) else { return false }
        f = e
        return true
    } }
    guard let e = f else { print("SIN CAMPO \(a[3])"); exit(2) }
    NSRunningApplication(processIdentifier: pid_t(a[2])!)?.activate(options: [.activateAllWindows])
    usleep(400_000)
    AXUIElementSetAttributeValue(e, "AXFocused" as CFString, kCFBooleanTrue)
    usleep(400_000)
    for ch in a[4].utf16 {
        var c = ch
        for down in [true, false] {
            let ev = CGEvent(keyboardEventSource: nil, virtualKey: 0, keyDown: down)
            ev?.keyboardSetUnicodeString(stringLength: 1, unicodeString: &c)
            ev?.postToPid(pid_t(a[2])!)
        }
        usleep(25_000)
    }
    print("escrito")
case "quit":  // «Salir» del menú de la app (⌘Q a secas también es «Bloquear pantalla»)
    guard let bar = get(app, "AXMenuBar") else { print("SIN MENU"); exit(2) }
    var q: AXUIElement?
    _ = walk(bar as! AXUIElement, 0) { e, _ in
        guard str(e, "AXRole") == "AXMenuItem", str(e, "AXMenuItemCmdChar") == "Q",
              str(e, "AXTitle").hasPrefix("Quit") || str(e, "AXTitle").hasPrefix("Salir") else { return false }
        q = e
        return true
    }
    guard let e = q else { print("SIN SALIR"); exit(2) }
    print("menú «\(str(e, "AXTitle"))» \(AXUIElementPerformAction(e, "AXPress" as CFString).rawValue)")
default:
    exit(64)
}
