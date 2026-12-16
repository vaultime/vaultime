// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppearanceContext } from "@/features/appearance/appearance-context";
import { LibraryContext } from "@/features/library/library-context";
import type { YearStats } from "@/lib/stats";
import { ShareDialog } from "./ShareDialog";

const STAGED = "/data/cache/documents/1/vaultime-2026.png";

const platform = vi.hoisted(() => ({
  saveFile: vi.fn(async (_options: unknown, write: (path: string) => Promise<unknown>) => {
    await write("/data/cache/documents/1/vaultime-2026.png");
    return "vaultime-2026.png";
  }),
}));
vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  ...platform,
  PHONE: true,
  DEVICE: "device",
  ANY_DEVICE: "device",
}));
const core = vi.hoisted(() => ({
  getThisPc: vi.fn(async () => ({ name: "Pixel" })),
  getCoverDataUrls: vi.fn(async () => ({})),
  saveShareImage: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", () => core);
vi.mock("./share-card-draw", () => ({ drawShareCard: vi.fn(async () => {}) }));
vi.mock("@/lib/share-card", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/share-card")>()),
  buildShareCard: () => ({ year: 2026, activeMs: 0, daysPlayed: 0, games: [] }),
  shareChoices: () => [],
}));

describe("the card of the year on a phone", () => {
  beforeEach(() => {
    HTMLCanvasElement.prototype.toBlob = function (done: BlobCallback) {
      done(new Blob(["card"], { type: "image/png" }));
    };
    // A clipboard that would take pictures, which a phone still leaves alone.
    vi.stubGlobal("ClipboardItem", class {});
    Object.defineProperty(navigator, "clipboard", { value: { write: vi.fn() }, configurable: true });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("saves through the file picker", async () => {
    // The phone offers no copy of the card.
    render(
      <AppearanceContext.Provider
        value={{ appearance: { ground: "graphite" }, mode: "dark", accentHues: [], accent: "#d1d1d1" } as never}
      >
        <LibraryContext.Provider value={{ summaries: [], looks: new Map(), covers: {} } as never}>
          <ShareDialog open onOpenChange={() => {}} stats={{ year: 2026 } as YearStats} now={new Date(2026, 10, 18)} />
        </LibraryContext.Provider>
      </AppearanceContext.Provider>,
    );
    fireEvent.click(await screen.findByRole("button", { name: /Save as PNG/ }));
    expect(await screen.findByText("Saved to vaultime-2026.png.")).toBeTruthy();
    // One spelling, so Android's picker gives the new file the type of a PNG.
    expect(platform.saveFile).toHaveBeenCalledWith(
      expect.objectContaining({ filters: [{ name: "PNG image", extensions: ["png"] }] }),
      expect.any(Function),
    );
    expect(core.saveShareImage).toHaveBeenCalledWith(STAGED, expect.any(String));
    expect(screen.queryByRole("button", { name: /Copy image/ })).toBeNull();
  });
});
