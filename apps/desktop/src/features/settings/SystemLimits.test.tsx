import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { LIMITS } from "../../shared/os";
import { SystemLimits } from "./PermissionsSection";

describe("límites del sistema", () => {
  it("en macOS no enseña nada", () => {
    const { container } = render(<SystemLimits limits={LIMITS.macos} />);
    expect(container.innerHTML).toBe("");
  });

  it("en Linux explica qué pasa con Wayland", () => {
    render(<SystemLimits limits={LIMITS.linux} />);
    expect(screen.getByText("Límites en este sistema")).toBeTruthy();
    expect(screen.getByText(/En Wayland ninguna app puede mirar la pantalla/)).toBeTruthy();
  });
});
