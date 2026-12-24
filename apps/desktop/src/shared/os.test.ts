import { describe, expect, it } from "vitest";
import { LIMITS, osOf, say } from "./os";

const TEXTS = [
  "Se guarda en el Llavero de macOS, nunca en los ajustes.",
  "Pulsa ⌘K para buscar.",
  "Buscando en este Mac…",
  "Al volver de Ajustes del Sistema.",
  "acta vive en la barra de menús.",
];

describe("textos por sistema", () => {
  it("en macOS no cambia ni una letra", () => {
    for (const t of TEXTS) expect(say(t, "macos")).toBe(t);
    expect(LIMITS.macos).toEqual([]);
  });

  it("en Windows y Linux no queda nada de macOS", () => {
    for (const os of ["windows", "linux"] as const) {
      for (const t of TEXTS) expect(say(t, os)).not.toMatch(/Mac|⌘|Llavero|Ajustes del Sistema|barra de menús/);
    }
    expect(say(TEXTS[0]!, "windows")).toBe("Se guarda en el Administrador de credenciales de Windows, nunca en los ajustes.");
    expect(say(TEXTS[1]!, "linux")).toBe("Pulsa Ctrl+K para buscar.");
  });

  it("reconoce el sistema por el navegador de la ventana", () => {
    expect(osOf("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15")).toBe("macos");
    expect(osOf("Mozilla/5.0 (Windows NT 10.0; Win64; x64) Edg/143")).toBe("windows");
    expect(osOf("Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15")).toBe("linux");
  });

  it("dice lo que cada sistema no permite", () => {
    expect(LIMITS.windows.join(" ")).toContain("calendario");
    expect(LIMITS.linux.join(" ")).toContain("Wayland");
  });
});
