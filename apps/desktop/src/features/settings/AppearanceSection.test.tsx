// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { AppearanceContext, type AppearanceState } from "@/features/appearance/appearance-context";
import { LibraryContext } from "@/features/library/library-context";
import { DEFAULT_APPEARANCE } from "@/lib/theme";
import { AppearanceSection } from "./AppearanceSection";

const platform = vi.hoisted(() => ({
  CAN: { saveFiles: true },
  DEVICE: "device",
  PHONE: true,
  openPicture: vi.fn(),
}));
vi.mock("@/lib/platform", () => platform);

const STAGED = "/data/cache/documents/1/beach.jpg";

function renderSection(chooseBackground: AppearanceState["chooseBackground"], background: string | null = null) {
  const appearance = {
    appearance: { ...DEFAULT_APPEARANCE, source: "picture" },
    mode: "dark",
    accent: "#d1d1d1",
    gameAccent: "#d1d1d1",
    background,
    backdrop: null,
    change: vi.fn(),
    chooseBackground,
    pickGameBackground: vi.fn(),
    clearBackground: vi.fn(),
  } as unknown as AppearanceState;
  render(
    <AppearanceContext.Provider value={appearance}>
      <LibraryContext.Provider value={{ summaries: [] } as never}>
        <AppearanceSection />
      </LibraryContext.Provider>
    </AppearanceContext.Provider>,
  );
}

describe("the background picture", () => {
  afterEach(() => {
    vi.clearAllMocks();
    platform.CAN.saveFiles = true;
  });

  it("picks through system picker", async () => {
    // On a phone too, whose copy goes once the core read it.
    const release = vi.fn(async () => {});
    platform.openPicture.mockResolvedValue({ path: STAGED, name: "beach.jpg", release });
    const chooseBackground = vi.fn(async () => {});
    renderSection(chooseBackground);

    fireEvent.click(screen.getByRole("button", { name: "Choose a picture" }));
    await waitFor(() => expect(release).toHaveBeenCalledTimes(1));
    expect(chooseBackground).toHaveBeenCalledWith(STAGED);
    // A picture, which a phone copies as the core reads one.
    expect(platform.openPicture).toHaveBeenCalledWith({ title: "Choose a background picture", typeName: "Pictures" });
  });

  it("keeps the picture in use", async () => {
    const refused = "This picture is too large. Pick one under 64 MB.";
    platform.openPicture.mockRejectedValue({ kind: "invalid", message: refused });
    const chooseBackground = vi.fn(async () => {});
    renderSection(chooseBackground);

    fireEvent.click(screen.getByRole("button", { name: "Choose a picture" }));
    expect((await screen.findByRole("alert")).textContent).toBe(refused);
    expect(chooseBackground).not.toHaveBeenCalled();
  });

  it("releases copy of non-picture", async () => {
    // The core refuses a file that is no picture, which the page says.
    const release = vi.fn(async () => {});
    platform.openPicture.mockResolvedValue({ path: STAGED, name: "notes.jpg", release });
    renderSection(vi.fn(async () => Promise.reject(new Error("this file is not a picture Vaultime can read."))));

    fireEvent.click(screen.getByRole("button", { name: "Choose a picture" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("This file is not a picture Vaultime can read.");
    // Other messages name the file, a path without spaces to wrap at.
    expect(alert.className).toContain("[overflow-wrap:anywhere]");
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("offered only where files open", () => {
    // The demo opens no files, so it offers only a game's art.
    platform.CAN.saveFiles = false;
    renderSection(vi.fn());
    expect(screen.queryByRole("button", { name: "Choose a picture" })).toBeNull();
    expect(screen.getByRole("button", { name: "Use a game's art" })).toBeTruthy();
  });

  it("keeps touch boxes apart", () => {
    // The buttons wrap on a touch screen, where each takes a full touch height.
    renderSection(vi.fn(), "data:image/png;base64,AA==");
    for (const name of ["Choose a picture", "Use a game's art", "Remove"]) {
      expect(screen.getByRole("button", { name }).className).toContain("pointer-coarse:h-12");
    }
  });
});
