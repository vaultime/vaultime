// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { getWindowSize, setWindowSize } from "@/lib/tauri";
import type { WindowPresetView, WindowSizeChoice, WindowSizeState } from "@/lib/types";
import { WindowSection } from "./WindowSection";

vi.mock("@/lib/tauri", () => ({ getWindowSize: vi.fn(), setWindowSize: vi.fn() }));

function sized(choice: WindowSizeChoice): WindowSizeState {
  const preset = (name: WindowPresetView["name"], width: number, height: number) => ({ name, width, height, fits: true });
  return {
    choice,
    applied: choice,
    presets: [preset("compact", 1024, 640), preset("standard", 1280, 800), preset("large", 1440, 900)],
  };
}

describe("WindowSection", () => {
  it("keeps a choice made meanwhile", async () => {
    vi.mocked(getWindowSize).mockResolvedValue(sized("standard"));
    let finishLarge = () => {};
    vi.mocked(setWindowSize).mockImplementation(async (choice) => {
      if (choice === "large") await new Promise<void>((resolve) => (finishLarge = resolve));
      return sized(choice);
    });
    render(<WindowSection />);

    fireEvent.click(await screen.findByRole("radio", { name: /Large/ }));
    fireEvent.click(screen.getByRole("radio", { name: /Compact/ }));
    expect(setWindowSize).toHaveBeenCalledTimes(1);
    await act(async () => finishLarge());

    await waitFor(() => expect(screen.getByRole("radio", { name: /Compact/ })).toHaveProperty("checked", true));
    expect(vi.mocked(setWindowSize).mock.calls).toEqual([["large"], ["compact"]]);
  });
});
