import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { api, isTauri } from "../api";
import { OS } from "../shared/os";
import { App } from "./App";
import "./styles.css";

// Dentro de Tauri el fondo lo pone el cristal nativo de la ventana. En Windows
// y Linux no hay: la ventana es opaca y el fondo es el de la propia página.
if (isTauri() && OS === "macos") document.documentElement.dataset.native = "";

function mount() {
  const root = document.getElementById("root");
  if (root) createRoot(root).render(<StrictMode><App /></StrictMode>);
}

// Mando de desarrollo para recorrer la UI en modo demo (no entra en producción):
// el grifo de eventos se instala antes de pintar para que vea todas las suscripciones.
if (import.meta.env.DEV && import.meta.env.VITE_ACTA_DEMO === "1") {
  void import("../dev/remote").then((m) => m.startRemote("main"));
  void import("../dev/tap").then((m) => m.installTap(api)).finally(mount);
} else mount();
