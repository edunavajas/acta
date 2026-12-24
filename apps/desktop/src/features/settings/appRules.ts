// Reglas de «Apps de reunión»: qué plataforma proponer para una app y qué
// forma tiene un identificador. Lógica pura.

import type { AppRule, Platform } from "../../api";
import { OS, type Os } from "../../shared/os";

export const PLATFORM_OPTIONS: { key: Platform; label: string }[] = [
  { key: "teams", label: "Teams" },
  { key: "meet", label: "Google Meet" },
  { key: "zoom", label: "Zoom" },
  { key: "slack", label: "Slack" },
  { key: "other", label: "Otra" },
];

/** Navegadores: ahí solo cuenta una pestaña de Google Meet. */
const BROWSERS = [
  "com.google.chrome",
  "com.apple.safari",
  "company.thebrowser.browser",
  "company.thebrowser.dia",
  "com.brave.browser",
  "com.microsoft.edgemac",
  "org.mozilla.firefox",
  "com.vivaldi.vivaldi",
  "com.operasoftware.opera",
  "org.chromium.chromium",
  "app.zen-browser.zen",
  "com.kagi.kagimacos",
  "com.duckduckgo.macos.browser",
  // Windows: el nombre del ejecutable.
  "chrome.exe",
  "msedge.exe",
  "firefox.exe",
  "brave.exe",
  "vivaldi.exe",
  "opera.exe",
  // Linux: el nombre del archivo .desktop.
  "google-chrome",
  "microsoft-edge",
  "firefox",
  "chromium",
  "brave-browser",
  "vivaldi-stable",
];

const preset = (bundleId: string, platform: Platform, isBrowser = false): AppRule => ({ bundleId, platform, isBrowser });

/** Apps habituales de cada sistema, para añadirlas con un toque cuando están instaladas. */
const PRESETS: Record<Os, AppRule[]> = {
  macos: [
    preset("com.microsoft.teams2", "teams"),
    preset("us.zoom.xos", "zoom"),
    preset("com.tinyspeck.slackmacgap", "slack"),
    preset("com.google.Chrome", "meet", true),
    preset("com.apple.Safari", "meet", true),
    preset("company.thebrowser.Browser", "meet", true),
    preset("com.brave.Browser", "meet", true),
    preset("com.microsoft.edgemac", "meet", true),
    preset("org.mozilla.firefox", "meet", true),
  ],
  windows: [
    preset("ms-teams.exe", "teams"),
    preset("zoom.exe", "zoom"),
    preset("slack.exe", "slack"),
    preset("chrome.exe", "meet", true),
    preset("msedge.exe", "meet", true),
    preset("firefox.exe", "meet", true),
    preset("brave.exe", "meet", true),
  ],
  linux: [
    preset("teams-for-linux", "teams"),
    preset("zoom", "zoom"),
    preset("slack", "slack"),
    preset("google-chrome", "meet", true),
    preset("firefox", "meet", true),
  ],
};
export const MEETING_PRESETS = PRESETS[OS];

/** La regla más probable para una app: se enseña para confirmarla, no se aplica sola. */
export function guessRule(bundleId: string, name = ""): AppRule {
  const id = bundleId.toLowerCase();
  if (BROWSERS.some((b) => id === b || id.startsWith(`${b}.`))) return { bundleId, platform: "meet", isBrowser: true };
  const hay = `${id} ${name.toLowerCase()}`;
  const platform: Platform = hay.includes("teams") ? "teams" : hay.includes("zoom") ? "zoom" : hay.includes("slack") ? "slack" : "other";
  return { bundleId, platform, isBrowser: false };
}
