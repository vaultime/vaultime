// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { save as saveDialog } from "@tauri-apps/plugin-dialog";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AppearanceContext } from "@/features/appearance/appearance-context";
import { LibraryContext } from "@/features/library/library-context";
import type { MonthStats, YearStats } from "@/lib/stats";
import { buildShareCard } from "@/lib/share-card";
import { getCoverDataUrls, getThisPc, saveShareImage } from "@/lib/tauri";
import { ShareDialog } from "./ShareDialog";

vi.mock("@tauri-apps/plugin-dialog", () => ({ save: vi.fn(async () => "C:/cards/year.png") }));
vi.mock("@/lib/tauri", () => ({
  getThisPc: vi.fn(async () => ({ name: "Desk" })),
  getCoverDataUrls: vi.fn(),
  saveShareImage: vi.fn(async () => {}),
}));
vi.mock("./share-card-draw", () => ({ drawShareCard: vi.fn(async () => {}) }));
// A card naming two games with covers and one with a typeset cover, 40 minutes of play, or none.
const sample = vi.hoisted(() => ({ played: true, files: true }));
vi.mock("@/lib/share-card", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/share-card")>()),
  buildShareCard: vi.fn(() =>
    sample.played
      ? {
          year: 2026,
          activeMs: 40 * 60_000,
          daysPlayed: 1,
          games: [
            { gameId: "hades", cover: "art://hades" },
            { gameId: "typeset", cover: null },
            { gameId: "celeste", cover: "art://celeste" },
          ],
        }
      : null,
  ),
  shareChoices: () => [],
}));
vi.mock("@/lib/platform", async (original) => {
  const actual = await original<typeof import("@/lib/platform")>();
  return {
    ...actual,
    CAN: new Proxy(actual.CAN, { get: (can, name) => (name === "saveFiles" ? sample.files : Reflect.get(can, name)) }),
  };
});

/** The dialog of `stats`, open or not, as of 18 November 2026. */
function dialogOf(stats: YearStats | MonthStats, open: boolean) {
  return (
    <AppearanceContext.Provider
      value={{ appearance: { ground: "graphite" }, mode: "dark", accentHues: [], accent: "#d1d1d1" } as never}
    >
      <LibraryContext.Provider value={{ summaries: [], looks: new Map(), covers: {} } as never}>
        <ShareDialog open={open} onOpenChange={() => {}} stats={stats} now={new Date(2026, 10, 18)} />
      </LibraryContext.Provider>
    </AppearanceContext.Provider>
  );
}

/** The dialog for `year`, or for its `month`, January as 0, as of 18 November 2026. */
function show(year = 2026, month: number | null = null) {
  const stats = month === null ? ({ year } as YearStats) : ({ year, month } as MonthStats);
  const view = render(dialogOf(stats, true));
  return { reopen: () => (view.rerender(dialogOf(stats, false)), view.rerender(dialogOf(stats, true))) };
}

/** Saves that failed before the one waited for, which never reach the save call. */
let failures = 0;

async function save(times: number) {
  const button = await screen.findByRole("button", { name: /Save as PNG/ });
  fireEvent.click(button);
  await waitFor(() => expect(vi.mocked(saveShareImage).mock.calls.length + failures).toBe(times));
}

beforeEach(() => {
  sample.played = true;
  sample.files = true;
  failures = 0;
  vi.mocked(getCoverDataUrls).mockReset();
  vi.mocked(getCoverDataUrls).mockImplementation(async (ids: string[]) =>
    Object.fromEntries(ids.map((id) => [id, `data:image/jpeg;base64,${id}`])),
  );
  vi.mocked(saveShareImage).mockClear();
  HTMLCanvasElement.prototype.toBlob = function (done: BlobCallback) {
    done(new Blob(["card"], { type: "image/png" }));
  };
});

describe("saving the card of the year", () => {
  it("keeps failed name off card", async () => {
    vi.mocked(getThisPc).mockRejectedValueOnce(new Error("busy"));
    show();
    expect(await screen.findByText(/The name could not be read, so the card shows none: busy/i)).toBeTruthy();
    expect(vi.mocked(buildShareCard).mock.calls.at(-1)?.[0].pcName).toBeNull();
  });

  it("reads shown covers once", async () => {
    // Once while the dialog stays open, and none for a game with a typeset cover.
    show();
    await save(1);
    await save(2);
    expect(getCoverDataUrls).toHaveBeenCalledTimes(1);
    expect(getCoverDataUrls).toHaveBeenCalledWith(["hades", "celeste"]);
  });

  it("offers both extension spellings", async () => {
    // GTK matches the extensions with their case.
    show();
    await save(1);
    expect(saveDialog).toHaveBeenCalledWith(
      expect.objectContaining({ filters: [{ name: "PNG image", extensions: ["png", "PNG"] }] }),
    );
  });

  it("reads covers again after failure", async () => {
    vi.mocked(getCoverDataUrls).mockRejectedValueOnce(new Error("busy"));
    show();
    fireEvent.click(await screen.findByRole("button", { name: /Save as PNG/ }));
    await screen.findByText("Busy");
    failures = 1;
    await save(2);
    expect(getCoverDataUrls).toHaveBeenCalledTimes(2);
    expect(vi.mocked(getCoverDataUrls).mock.calls[1][0]).toEqual(["hades", "celeste"]);
  });
});

describe("the card of a year", () => {
  it("builds no card while closed", async () => {
    // The page keeps the dialog while its play moves on every minute, as while a game runs.
    vi.mocked(buildShareCard).mockClear();
    const minute = (playedMs: number) => ({ year: 2026, playedMs }) as YearStats;
    const view = render(dialogOf(minute(1), false));
    view.rerender(dialogOf(minute(2), false));
    expect(buildShareCard).not.toHaveBeenCalled();
    view.rerender(dialogOf(minute(3), true));
    await screen.findByRole("img", { name: /^2026 in play: / });
    expect(vi.mocked(buildShareCard).mock.calls.at(-1)?.[0].stats).toEqual(minute(3));
    // Once it has closed, the next minutes build nothing.
    view.rerender(dialogOf(minute(3), false));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    vi.mocked(buildShareCard).mockClear();
    view.rerender(dialogOf(minute(4), false));
    view.rerender(dialogOf(minute(5), false));
    expect(buildShareCard).not.toHaveBeenCalled();
  });

  it("names its play in words", async () => {
    show();
    expect(await screen.findByRole("img", { name: "2026 in play: forty minutes of active play on 1 day." })).toBeTruthy();
  });

  it("says a past year had none", () => {
    sample.played = false;
    show(2024);
    expect(screen.getByText("Nothing played in 2024")).toBeTruthy();
    expect(screen.queryByText(/Once you play/)).toBeNull();
  });

  it("draws no empty footer", () => {
    sample.files = false;
    show();
    expect(screen.queryByRole("button", { name: /Save as PNG/ })).toBeNull();
    expect([...document.querySelectorAll("[role=dialog] div")].filter((box) => box.className.includes("border-t") && !box.textContent)).toEqual([]);
  });
});

describe("the card of a month", () => {
  it("names the month", async () => {
    show(2026, 9);
    expect(screen.getByRole("heading", { name: "Share your month" })).toBeTruthy();
    expect(screen.getByText("Stats, October 2026")).toBeTruthy();
    expect(screen.getByText(/^A picture of October in play, made on this /)).toBeTruthy();
    expect(screen.getByText("Calendar of the month")).toBeTruthy();
    expect(await screen.findByRole("img", { name: "October in play: forty minutes of active play on 1 day." })).toBeTruthy();
  });

  it("saves under the month", async () => {
    show(2025, 10);
    await save(1);
    expect(saveDialog).toHaveBeenCalledWith(expect.objectContaining({ defaultPath: "vaultime-2025-11.png" }));
  });

  it("tells this month waits for play", () => {
    sample.played = false;
    show(2026, 10);
    expect(screen.getByText("Nothing to share for November yet")).toBeTruthy();
    expect(screen.getByText("Once you play, your month fills in here, day by day.")).toBeTruthy();
  });
});

describe("copying the card of the year", () => {
  beforeEach(() => {
    vi.stubGlobal(
      "ClipboardItem",
      class {
        items: Record<string, Promise<Blob>>;
        constructor(items: Record<string, Promise<Blob>>) {
          this.items = items;
        }
      },
    );
    const write = async ([item]: { items: Record<string, Promise<Blob>> }[]) => void (await item.items["image/png"]);
    Object.defineProperty(navigator, "clipboard", { value: { write }, configurable: true });
  });
  afterEach(() => {
    vi.unstubAllGlobals();
    Reflect.deleteProperty(navigator, "clipboard");
  });

  it("says why drawing failed", async () => {
    // The card was not copied, and the Copy button stays.
    vi.mocked(getCoverDataUrls).mockRejectedValueOnce(new Error("busy"));
    show();
    fireEvent.click(await screen.findByRole("button", { name: /Copy image/ }));
    expect(await screen.findByText("Busy")).toBeTruthy();
    expect(screen.queryByText(/does not let Vaultime put a picture on the clipboard/)).toBeNull();
    expect(screen.getByRole("button", { name: /Copy image/ })).toBeTruthy();
  });

  it("keeps Copy after a refusal", async () => {
    const write = vi
      .fn()
      .mockRejectedValueOnce(new DOMException("Document is not focused.", "NotAllowedError"))
      .mockResolvedValue(undefined);
    Object.defineProperty(navigator, "clipboard", { value: { write }, configurable: true });
    show();
    fireEvent.click(await screen.findByRole("button", { name: /Copy image/ }));
    expect(await screen.findByText(/did not take the picture: .*Document is not focused\. Try again/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: /Copy image/ }));
    expect(await screen.findByRole("button", { name: /Copied/ })).toBeTruthy();
    expect(write).toHaveBeenCalledTimes(2);
  });

  it("reopens without old notice", async () => {
    vi.mocked(getCoverDataUrls).mockRejectedValueOnce(new Error("busy"));
    const { reopen } = show();
    fireEvent.click(await screen.findByRole("button", { name: /Copy image/ }));
    await screen.findByText("Busy");
    reopen();
    expect(screen.queryByText("Busy")).toBeNull();
  });
});
