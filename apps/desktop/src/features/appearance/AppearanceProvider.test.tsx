// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { useSettings } from "@/features/settings/settings-context";
import { SettingsProvider } from "@/features/settings/SettingsProvider";
import { hexToOklch } from "@/lib/color";
import {
  APPEARANCE_CACHE_KEY,
  APPEARANCE_GAME_CACHE_KEY,
  APPEARANCE_SAVE_DELAY_MS,
  BACKGROUND_BLUR_PX,
  BACKGROUND_DIM_PERCENT,
  WINDOW_LOOK_INTERVAL_MS,
} from "@/lib/constants";
import { SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import { useAppearance, type GamesInFront } from "./appearance-context";
import { AppearanceProvider } from "./AppearanceProvider";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  listSettings: vi.fn(),
  setSetting: vi.fn(async () => {}),
  getBackgroundImage: vi.fn(async () => null),
  setBackgroundImage: vi.fn(async () => "data:image/jpeg;base64,cGljdHVyZQ=="),
  clearBackgroundImage: vi.fn(async () => true),
  setWindowLook: vi.fn(async () => true),
}));
vi.mock("@/lib/game-tint", async (original) => ({
  ...(await original<typeof import("@/lib/game-tint")>()),
  averageLightness: vi.fn(async () => 0.9),
}));

function Probe() {
  const { appearance } = useAppearance();
  const { reload } = useSettings();
  return (
    <button type="button" onClick={() => void reload()}>
      {appearance.accent}
    </button>
  );
}

const TEAL = { cover: "/covers/teal.jpg", colors: [{ hue: 190, chroma: 0.12 }], lightness: 0.4 };
const ORANGE = { cover: "/covers/orange.jpg", colors: [{ hue: 50, chroma: 0.15 }], lightness: 0.6 };

beforeEach(() => localStorage.clear());

/** Puts `cover` in front, unless the library has not told one, and shows what lies behind the pages. */
function BackdropProbe({ cover, lightness = 0.9 }: { cover: string | null; lightness?: number }) {
  const { backdrop, backdropDim, showGames, change } = useAppearance();
  useEffect(() => {
    if (cover) showGames({ page: { cover, colors: [], lightness }, home: { cover, colors: [], lightness } });
  }, [cover, lightness, showGames]);
  return (
    <>
      <output aria-label="Backdrop">{backdrop ?? "none"}</output>
      <output aria-label="Dim">{backdropDim}</output>
      <button type="button" onClick={() => change({ source: "none" })}>
        None
      </button>
    </>
  );
}

describe("the backdrop", () => {
  it("shows the game in front", async () => {
    // Light art dims more, and picking None takes the backdrop away.
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/snowfield.jpg" />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const backdrop = await screen.findByLabelText("Backdrop");
    await waitFor(() => expect(backdrop.textContent).toBe("/covers/snowfield.jpg"));
    // 55 percent, and 20 more for art at 0.9, 0.4 above the bright line.
    await waitFor(() => expect(screen.getByLabelText("Dim").textContent).toBe("75"));
    fireEvent.click(screen.getByRole("button", { name: "None" }));
    expect(backdrop.textContent).toBe("none");
  });

  it("light mode dims dark art", async () => {
    // In light mode the text is dark, so dark art needs more dim.
    vi.mocked(api.listSettings).mockResolvedValueOnce([
      { key: SETTINGS.appearanceMode.key, value: "light", updated_at: "2026-11-17T07:00:00.000Z" },
    ]);
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/night.jpg" lightness={0.1} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const dim = await screen.findByLabelText("Dim");
    await waitFor(() => expect(dim.textContent).toBe("75"));
  });
});

/** Dim and blur a player set for a background picture before the update. */
const EARLIER_DIM_AND_BLUR = [
  { key: SETTINGS.backgroundDim.key, value: "82", updated_at: "2026-10-20T08:00:00.000Z" },
  { key: SETTINGS.backgroundBlur.key, value: "8", updated_at: "2026-10-20T08:00:00.000Z" },
];

describe("an update", () => {
  it("keeps an earlier background picture", async () => {
    // The picture was chosen before the background could follow the game.
    vi.mocked(api.listSettings).mockResolvedValueOnce(EARLIER_DIM_AND_BLUR);
    vi.mocked(api.setSetting).mockClear();
    vi.mocked(api.getBackgroundImage).mockResolvedValueOnce("data:image/png;base64,cGljdHVyZQ==");
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/teal.jpg" />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const backdrop = await screen.findByLabelText("Backdrop");
    await waitFor(() => expect(backdrop.textContent).toBe("data:image/png;base64,cGljdHVyZQ=="));
    expect(api.setSetting).toHaveBeenCalledWith(SETTINGS.backgroundSource.key, "picture");
    expect(api.setSetting).not.toHaveBeenCalledWith(SETTINGS.backgroundDim.key, expect.anything());
    expect(api.setSetting).not.toHaveBeenCalledWith(SETTINGS.backgroundBlur.key, expect.anything());
  });

  it("keeps a dim set before the read", async () => {
    // The picture comes after the player set a dim, which an earlier
    // version never left.
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    let answer: (picture: string | null) => void = () => {};
    vi.mocked(api.getBackgroundImage).mockReturnValueOnce(
      new Promise((resolve) => {
        answer = resolve;
      }),
    );
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <DimProbe />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const set = await screen.findByRole("button", { name: "Set" });
    vi.mocked(api.setSetting).mockClear();
    fireEvent.click(set);
    await waitFor(() => expect(api.setSetting).toHaveBeenCalledOnce());
    await act(async () => answer(null));
    expect(api.setSetting).toHaveBeenCalledOnce();
    expect(api.setSetting).toHaveBeenCalledWith(SETTINGS.backgroundDim.key, "40");
    expect(screen.getByRole("status", { name: "Dim" }).textContent).toBe("40");
  });

  it("starts art at default dim", async () => {
    // Without a picture the earlier dim and blur give way to the defaults.
    vi.mocked(api.listSettings).mockResolvedValueOnce(EARLIER_DIM_AND_BLUR);
    vi.mocked(api.setSetting).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/teal.jpg" lightness={0.4} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const dim = await screen.findByLabelText("Dim");
    await waitFor(() => expect(dim.textContent).toBe(String(BACKGROUND_DIM_PERCENT.default)));
    expect(api.setSetting).toHaveBeenCalledWith(SETTINGS.backgroundSource.key, "game");
    expect(api.setSetting).toHaveBeenCalledWith(SETTINGS.backgroundBlur.key, String(BACKGROUND_BLUR_PX.default));
  });

  it("saves nothing on fresh install", async () => {
    // Saving nothing lets a restore still bring the look of a backup.
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    vi.mocked(api.getBackgroundImage).mockClear();
    vi.mocked(api.setSetting).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/teal.jpg" lightness={0.4} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    await screen.findByLabelText("Dim");
    await waitFor(() => expect(api.getBackgroundImage).toHaveBeenCalled());
    await Promise.resolve();
    expect(api.setSetting).not.toHaveBeenCalled();
  });

  it("decides nothing on unreadable settings", async () => {
    vi.mocked(api.listSettings).mockRejectedValueOnce(new Error("locked"));
    vi.mocked(api.getBackgroundImage).mockClear();
    vi.mocked(api.getBackgroundImage).mockResolvedValueOnce("data:image/png;base64,cGljdHVyZQ==");
    vi.mocked(api.setSetting).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/teal.jpg" lightness={0.4} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    await screen.findByLabelText("Dim");
    await waitFor(() => expect(api.getBackgroundImage).toHaveBeenCalled());
    await Promise.resolve();
    expect(api.setSetting).not.toHaveBeenCalled();
  });

  it("leaves dim and blur alone", async () => {
    // A background source was chosen before, so the update has nothing to move.
    vi.mocked(api.listSettings).mockResolvedValueOnce([
      ...EARLIER_DIM_AND_BLUR,
      { key: SETTINGS.backgroundSource.key, value: "game", updated_at: "2026-11-17T08:00:00.000Z" },
    ]);
    vi.mocked(api.setSetting).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover="/covers/teal.jpg" lightness={0.4} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    expect((await screen.findByLabelText("Dim")).textContent).toBe("82");
    await waitFor(() => expect(api.getBackgroundImage).toHaveBeenCalled());
    expect(api.setSetting).not.toHaveBeenCalled();
  });
});

describe("a start", () => {
  it("shows game of last run", async () => {
    // The library is not read yet, so the cache of the last run decides.
    localStorage.setItem(APPEARANCE_GAME_CACHE_KEY, JSON.stringify(ORANGE));
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <BackdropProbe cover={null} />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    expect((await screen.findByLabelText("Backdrop")).textContent).toBe("/covers/orange.jpg");
  });
});

/** Picks a picture and removes it, and shows the picture the page holds. */
function PictureProbe() {
  const { background, chooseBackground, clearBackground } = useAppearance();
  return (
    <>
      <output aria-label="Picture">{background ?? "none"}</output>
      <button type="button" onClick={() => void chooseBackground("C:/pictures/sky.png")}>
        Choose
      </button>
      <button type="button" onClick={() => void clearBackground()}>
        Remove
      </button>
    </>
  );
}

describe("the background picture", () => {
  it("removes it after its import", async () => {
    // The core still imports the picture as the player removes it.
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    let imported: (picture: string) => void = () => {};
    vi.mocked(api.setBackgroundImage).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          imported = resolve;
        }),
    );
    vi.mocked(api.clearBackgroundImage).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <PictureProbe />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    await waitFor(() => expect(api.getBackgroundImage).toHaveBeenCalled());
    fireEvent.click(screen.getByRole("button", { name: "Choose" }));
    fireEvent.click(screen.getByRole("button", { name: "Remove" }));
    await waitFor(() => expect(api.setBackgroundImage).toHaveBeenCalled());
    expect(api.clearBackgroundImage).not.toHaveBeenCalled();
    await act(async () => imported("data:image/jpeg;base64,cGljdHVyZQ=="));
    await waitFor(() => expect(api.clearBackgroundImage).toHaveBeenCalledOnce());
    await waitFor(() => expect(screen.getByLabelText("Picture").textContent).toBe("none"));
  });
});

function GamesProbe({ games }: { games: GamesInFront | null }) {
  const { showGames } = useAppearance();
  useEffect(() => {
    if (games) showGames(games);
  }, [games, showGames]);
  return <p>Probe</p>;
}

/** Shows or hides the page, as the window does when it goes to the tray. */
function setPageVisible(visible: boolean) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => (visible ? "visible" : "hidden") });
  document.dispatchEvent(new Event("visibilitychange"));
}

/** The hue of the accent the window look last sent, of the page or of Home. */
function sentHue(look: 0 | 1 = 0) {
  return hexToOklch(vi.mocked(api.setWindowLook).mock.lastCall![look].iconAccent)!.hue;
}

describe("the window look", () => {
  it("matches page while seen", async () => {
    // It waits for the games in front and shows the game played last in the tray.
    vi.useFakeTimers({ shouldAdvanceTime: true });
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    vi.mocked(api.setWindowLook).mockClear();
    const tree = (games: GamesInFront | null) => (
      <SettingsProvider>
        <AppearanceProvider>
          <GamesProbe games={games} />
        </AppearanceProvider>
      </SettingsProvider>
    );
    try {
      const { rerender } = render(tree(null));
      await screen.findByText("Probe");
      expect(api.setWindowLook).not.toHaveBeenCalled();

      rerender(tree({ page: TEAL, home: ORANGE }));
      await waitFor(() => expect(api.setWindowLook).toHaveBeenCalledOnce());
      expect(Math.abs(sentHue() - TEAL.colors[0].hue)).toBeLessThan(5);
      // The next start takes Home, so browsing never rewrites it.
      expect(Math.abs(sentHue(1) - ORANGE.colors[0].hue)).toBeLessThan(5);

      act(() => setPageVisible(false));
      await vi.advanceTimersByTimeAsync(WINDOW_LOOK_INTERVAL_MS);
      await waitFor(() => expect(Math.abs(sentHue() - ORANGE.colors[0].hue)).toBeLessThan(5));
      // The next start opens Home, so only the game played last is kept for it.
      expect(JSON.parse(localStorage.getItem(APPEARANCE_GAME_CACHE_KEY)!)).toEqual(ORANGE);
      const cached = JSON.parse(localStorage.getItem(APPEARANCE_CACHE_KEY)!);
      expect(cached.tokens.dark["--accent"]).toMatch(/ 5\d(\.\d+)?\)$/);
    } finally {
      setPageVisible(true);
      vi.useRealTimers();
    }
  });
});

/** Shows the text size and picks the largest. */
function TextSizeProbe() {
  const { appearance, change } = useAppearance();
  return (
    <button type="button" onClick={() => change({ textSize: 150 })}>
      {appearance.textSize}
    </button>
  );
}

/** A slider of the dim that moves in steps, as a drag does, and one that sets it at once. */
function DimProbe() {
  const { appearance, change } = useAppearance();
  return (
    <>
      <output aria-label="Dim">{appearance.dim}</output>
      <button type="button" onClick={() => [31, 32, 33].forEach((dim) => change({ dim }, { gradual: true }))}>
        Drag
      </button>
      <button type="button" onClick={() => change({ dim: 40 })}>
        Set
      </button>
    </>
  );
}

describe("saving a look", () => {
  async function show() {
    vi.mocked(api.listSettings).mockResolvedValueOnce([]);
    const view = render(
      <SettingsProvider>
        <AppearanceProvider>
          <DimProbe />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    await screen.findByRole("button", { name: "Drag" });
    vi.mocked(api.setSetting).mockClear();
    return view;
  }
  const dimSaves = () => vi.mocked(api.setSetting).mock.calls.filter(([key]) => key === SETTINGS.backgroundDim.key);

  it("saves a drag once it rests", async () => {
    await show();
    vi.useFakeTimers();
    try {
      fireEvent.click(screen.getByRole("button", { name: "Drag" }));
      expect(screen.getByRole("status", { name: "Dim" }).textContent).toBe("33");
      expect(dimSaves()).toEqual([]);
      await act(async () => vi.advanceTimersByTime(APPEARANCE_SAVE_DELAY_MS));
      expect(dimSaves()).toEqual([[SETTINGS.backgroundDim.key, "33"]]);
    } finally {
      vi.useRealTimers();
    }
  });

  it("saves a waiting drag on close", async () => {
    const { unmount } = await show();
    fireEvent.click(screen.getByRole("button", { name: "Drag" }));
    unmount();
    expect(dimSaves()).toEqual([[SETTINGS.backgroundDim.key, "33"]]);
  });

  it("saves waiting drag when hidden", async () => {
    await show();
    fireEvent.click(screen.getByRole("button", { name: "Drag" }));
    act(() => setPageVisible(false));
    try {
      expect(dimSaves()).toEqual([[SETTINGS.backgroundDim.key, "33"]]);
    } finally {
      act(() => setPageVisible(true));
    }
  });

  it("drops a drag a set replaces", async () => {
    await show();
    vi.useFakeTimers();
    try {
      fireEvent.click(screen.getByRole("button", { name: "Drag" }));
      fireEvent.click(screen.getByRole("button", { name: "Set" }));
      await act(async () => vi.advanceTimersByTime(APPEARANCE_SAVE_DELAY_MS));
      expect(dimSaves()).toEqual([[SETTINGS.backgroundDim.key, "40"]]);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe("the text size", () => {
  it("grows text from stored size", async () => {
    // It also caches the size for the next start and saves a new one.
    vi.mocked(api.listSettings).mockResolvedValueOnce([
      { key: SETTINGS.textSize.key, value: "130", updated_at: "2026-12-01T20:00:00.000Z" },
    ]);
    vi.mocked(api.setSetting).mockClear();
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <TextSizeProbe />
        </AppearanceProvider>
      </SettingsProvider>,
    );
    const root = document.documentElement.style;
    const stored = await screen.findByRole("button", { name: "130" });
    expect(root.getPropertyValue("--app-text-scale")).toBe("1.3");
    fireEvent.click(stored);
    expect(await screen.findByRole("button", { name: "150" })).toBeDefined();
    expect(root.getPropertyValue("--app-text-scale")).toBe("1.5");
    await waitFor(() => expect(JSON.parse(localStorage.getItem(APPEARANCE_CACHE_KEY)!).textScale).toBe(1.5));
    expect(api.setSetting).toHaveBeenCalledWith(SETTINGS.textSize.key, "150");
    root.removeProperty("--app-text-scale");
  });
});

describe("the look after a restore", () => {
  it("follows the settings the restore brought", async () => {
    vi.mocked(api.listSettings)
      .mockResolvedValueOnce([])
      .mockResolvedValueOnce([{ key: SETTINGS.appearanceAccent.key, value: "teal", updated_at: "2026-10-20T08:00:00.000Z" }]);
    render(
      <SettingsProvider>
        <AppearanceProvider>
          <Probe />
        </AppearanceProvider>
      </SettingsProvider>,
    );

    fireEvent.click(await screen.findByRole("button", { name: "game" }));
    expect(await screen.findByRole("button", { name: "teal" })).toBeDefined();
  });
});
