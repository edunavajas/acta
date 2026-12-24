import { StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { isTauri } from "../api";
import { OS } from "../shared/os";
import { Overlay } from "./Overlay";

// Dentro de Tauri la cápsula ocupa la ventana. Solo macOS pone un cristal nativo detrás.
if (isTauri()) document.documentElement.dataset.native = OS === "macos" ? "" : "solid";

if (import.meta.env.DEV && import.meta.env.VITE_ACTA_DEMO === "1") void import("../dev/remote").then((m) => m.startRemote("overlay"));

const root = document.getElementById("root");
if (root) createRoot(root).render(<StrictMode><Overlay /></StrictMode>);
