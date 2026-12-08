// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { PathText } from "./PathText";

describe("PathText", () => {
  it("breaks after separators", () => {
    const { container } = render(<PathText path="C:\Games\Velvet Static/bin/VelvetStatic.exe" />);
    const text = container.firstElementChild!;
    expect(text.textContent).toBe("C:\\Games\\Velvet Static/bin/VelvetStatic.exe");
    expect(text.innerHTML.split("<wbr>")).toEqual(["C:\\", "Games\\", "Velvet Static/", "bin/", "VelvetStatic.exe"]);
    expect(text.className).not.toContain("break-all");
  });
});
