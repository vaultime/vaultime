// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { LinkDigits } from "./LinkDigits";
import { QrCode } from "./QrCode";

describe("a QR code", () => {
  it("fills dark runs at once", () => {
    // Each run of dark modules in a row is one step, inside the quiet zone.
    render(<QrCode rows={["1101", "0000", "0111", "1000"]} label="Code" />);
    const code = screen.getByRole("img", { name: "Code" });
    expect(code.getAttribute("viewBox")).toBe("-4 -4 12 12");
    expect(code.querySelector("path")?.getAttribute("d")).toBe("M0 0h2v1h-2zM3 0h1v1h-1zM1 2h3v1h-3zM0 3h1v1h-1z");
  });
});

describe("the digits to compare", () => {
  it("shows digits in two groups", () => {
    // Screen readers read them one by one instead.
    render(<LinkDigits digits="482915" />);
    expect(screen.getByText("Digits 4 8 2 9 1 5")).toBeTruthy();
    expect(screen.getByText("482 915").getAttribute("aria-hidden")).toBe("true");
  });
});
