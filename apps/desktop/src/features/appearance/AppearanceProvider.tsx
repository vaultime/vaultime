// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import {
  AppearanceContext,
  type AppearanceState,
  type GameInFront,
  type GamesInFront,
} from "@/features/appearance/appearance-context";
import { useSettings } from "@/features/settings/settings-context";
import {
  APPEARANCE_CACHE_KEY,
  APPEARANCE_GAME_CACHE_KEY,
  APPEARANCE_SAVE_DELAY_MS,
  BACKGROUND_BLUR_PX,
  BACKGROUND_CONTRAST_DIM_PER_LIGHTNESS,
  BACKGROUND_CONTRAST_LIGHTNESS,
  BACKGROUND_DIM_PERCENT,
  BACKGROUND_HEADER_OPACITY_PERCENT,
  BACKGROUND_PANEL_OPACITY_PERCENT,
  GAME_ACCENT,
  WINDOW_LOOK_INTERVAL_MS,
} from "@/lib/constants";
import { averageLightness } from "@/lib/game-tint";
import { useContrast } from "@/lib/page-environment";
import { CAN, PHONE } from "@/lib/platform";
import { appearanceFromSettings, appearanceSaves, SETTINGS } from "@/lib/settings";
import * as api from "@/lib/tauri";
import {
  accentHues,
  accentInUse,
  resolveMode,
  themeTokens,
  windowLook,
  type Appearance,
  type ThemeMode,
} from "@/lib/theme";
import { usePageVisible } from "@/lib/use-page-visible";
import { logFailure } from "@/lib/utils";

const DARK_QUERY = "(prefers-color-scheme: dark)";

/**
 * What `public/theme-boot.js` puts on the page before the first paint. It
 * keeps the tokens of both modes, so System mode follows the system at start.
 */
interface CachedLook {
  appearance: Pick<Appearance, "mode">;
  tokens: Record<ThemeMode, Record<string, string>>;
  /** How much the text grows, as `--app-text-scale`, null on a phone. */
  textScale: number | null;
}

const TEXT_SCALE = "--app-text-scale";

const NO_GAMES: GamesInFront = { page: null, home: null };

/** The game of Home in the last run, also as the page's, as a start opens Home. */
function cachedGames(): GamesInFront {
  try {
    const home: unknown = JSON.parse(localStorage.getItem(APPEARANCE_GAME_CACHE_KEY) ?? "null");
    return isGameInFront(home) ? { page: home, home } : NO_GAMES;
  } catch {
    return NO_GAMES;
  }
}

function isGameInFront(value: unknown): value is GameInFront {
  const game = value as Partial<GameInFront> | null | undefined;
  return (
    typeof game === "object" &&
    game !== null &&
    (game.cover === null || typeof game.cover === "string") &&
    (game.lightness === null || typeof game.lightness === "number") &&
    Array.isArray(game.colors) &&
    game.colors.every((color) => typeof color?.hue === "number" && typeof color?.chroma === "number")
  );
}

function sameGame(a: GameInFront | null, b: GameInFront | null): boolean {
  if (!a || !b) return a === b;
  return (
    a.cover === b.cover &&
    a.colors.length === b.colors.length &&
    a.colors.every((color, index) => color.hue === b.colors[index].hue && color.chroma === b.colors[index].chroma)
  );
}

function systemIsDark(): boolean {
  try {
    return window.matchMedia(DARK_QUERY).matches;
  } catch {
    return true;
  }
}

/**
 * Puts the tokens on the page root, as `theme-boot.js` does at start. Hover
 * transitions stay off for that frame, so the whole page switches at once.
 */
function applyLook(mode: ThemeMode, tokens: Record<string, string>) {
  const root = document.documentElement;
  root.classList.add("appearance-switch");
  for (const [name, value] of Object.entries(tokens)) root.style.setProperty(name, value);
  root.style.colorScheme = mode;
  root.classList.toggle("dark", mode === "dark");
  requestAnimationFrame(() => requestAnimationFrame(() => root.classList.remove("appearance-switch")));
}

/** Dark or light, a ground tone, an accent and a background picture, for the whole app. */
export function AppearanceProvider({ children }: { children: ReactNode }) {
  const { values, read, save, reloads } = useSettings();
  const [appearance, setAppearance] = useState<Appearance>(() => appearanceFromSettings(values));
  // A restore onto a PC that never chose a look brings the look of the backup.
  const [seenReloads, setSeenReloads] = useState(reloads);
  // The settings as read at start, which settling the look of an earlier
  // version decides by, so a change made in this run is never taken for one
  // it left.
  const [startValues] = useState(values);
  if (reloads !== seenReloads) {
    setSeenReloads(reloads);
    setAppearance(appearanceFromSettings(values));
  }
  const [systemDark, setSystemDark] = useState(systemIsDark);
  const [background, setBackground] = useState<string | null>(null);
  const [games, setGames] = useState<GamesInFront>(cachedGames);
  // Until the library tells which games are in front, the window keeps the look the core restored.
  const [gamesKnown, setGamesKnown] = useState(false);
  const [pictureLightness, setPictureLightness] = useState<{ of: string; value: number | null } | null>(null);
  // Drags wait a moment before they are saved, so a slider saves once.
  const pending = useRef(new Map<string, { saveNow: () => void; timer: number }>());

  useEffect(() => {
    const query = window.matchMedia(DARK_QUERY);
    const follow = () => setSystemDark(query.matches);
    query.addEventListener("change", follow);
    return () => query.removeEventListener("change", follow);
  }, []);

  // A change still waiting when the window hides, as closing it to the
  // tray does, or when the app closes is saved right away.
  useEffect(() => {
    const waiting = pending.current;
    const saveWaiting = () => {
      for (const { saveNow, timer } of waiting.values()) {
        window.clearTimeout(timer);
        saveNow();
      }
      waiting.clear();
    };
    const onHidden = () => {
      if (document.visibilityState === "hidden") saveWaiting();
    };
    document.addEventListener("visibilitychange", onHidden);
    return () => {
      document.removeEventListener("visibilitychange", onHidden);
      saveWaiting();
    };
  }, []);

  const seen = usePageVisible();
  const mode = resolveMode(appearance.mode, systemDark);
  const gameAccent = accentInUse(GAME_ACCENT, games.page?.colors ?? []);
  const accent = appearance.accent === GAME_ACCENT ? gameAccent : appearance.accent;
  // The next start opens Home, lit by the game picked for it or the one
  // playing or played last.
  const homeAccent =
    appearance.accent === GAME_ACCENT ? accentInUse(GAME_ACCENT, games.home?.colors ?? []) : appearance.accent;
  // The window and its icons match the page while it is seen. In the tray
  // they show the game of Home.
  const windowAccent = seen ? accent : homeAccent;
  const contrast = useContrast();
  const tokens = useMemo(
    () => themeTokens(mode, appearance.ground, accent, contrast),
    [mode, appearance.ground, accent, contrast],
  );

  // Set again only when the tokens change, not for a step of the background's dim or blur.
  useLayoutEffect(() => applyLook(mode, tokens), [mode, tokens]);

  // A phone follows the text size of its system instead.
  const textScale = PHONE ? null : appearance.textSize / 100;
  useLayoutEffect(() => {
    const root = document.documentElement.style;
    if (textScale === null) root.removeProperty(TEXT_SCALE);
    else root.setProperty(TEXT_SCALE, String(textScale));
  }, [textScale]);

  // The copy the next start paints first, written when what it holds changes.
  useEffect(() => {
    // The demo on the website leaves nothing in the visitor's browser.
    if (!CAN.keepLocalData) return;
    try {
      const cached: CachedLook = {
        appearance: { mode: appearance.mode },
        tokens: {
          dark: themeTokens("dark", appearance.ground, homeAccent, contrast),
          light: themeTokens("light", appearance.ground, homeAccent, contrast),
        },
        textScale,
      };
      localStorage.setItem(APPEARANCE_CACHE_KEY, JSON.stringify(cached));
    } catch {
      // Without storage the next start shows the default look for a moment.
    }
  }, [appearance.mode, appearance.ground, homeAccent, contrast, textScale]);

  // Written apart from the look, only when the game changes.
  useEffect(() => {
    if (!gamesKnown || !CAN.keepLocalData) return;
    try {
      localStorage.setItem(APPEARANCE_GAME_CACHE_KEY, JSON.stringify(games.home));
    } catch {
      // Without storage the next start shows the art once the library is read.
    }
  }, [games.home, gamesKnown]);

  // The tray icon takes the accent, the title bar the ground and the chosen
  // mode. A change goes out at
  // once, a color dragged around in the picker at most once per interval and
  // once more where it stops.
  const windowLookSentAt = useRef(Number.NEGATIVE_INFINITY);
  const waitForGames = appearance.accent === GAME_ACCENT && !gamesKnown;
  useEffect(() => {
    if (waitForGames || !CAN.colorWindow) return;
    const send = () => {
      windowLookSentAt.current = performance.now();
      api
        .setWindowLook(
          windowLook(mode, appearance.ground, windowAccent, appearance.mode),
          windowLook(mode, appearance.ground, homeAccent, appearance.mode),
        )
        .catch(logFailure("coloring the window and its icons"));
    };
    const wait = windowLookSentAt.current + WINDOW_LOOK_INTERVAL_MS - performance.now();
    if (wait <= 0) {
      send();
      return;
    }
    const timer = window.setTimeout(send, wait);
    return () => window.clearTimeout(timer);
  }, [mode, appearance.ground, windowAccent, homeAccent, appearance.mode, waitForGames]);

  const backdrop =
    appearance.source === "game" ? (games.page?.cover ?? null) : appearance.source === "picture" ? background : null;

  // Cover art brings its lightness, a picture of your own is read once it shows.
  const picture = appearance.source === "picture" ? background : null;
  useEffect(() => {
    if (!picture) return;
    let cancelled = false;
    void averageLightness(picture).then((value) => {
      if (!cancelled) setPictureLightness({ of: picture, value });
    });
    return () => {
      cancelled = true;
    };
  }, [picture]);
  const artLightness =
    appearance.source === "game"
      ? (games.page?.lightness ?? null)
      : pictureLightness?.of === picture
        ? pictureLightness.value
        : null;

  // Art near the color of the text takes more dim, so text keeps its contrast.
  const towardText = artLightness === null ? 0 : mode === "dark" ? artLightness : 1 - artLightness;
  const contrastLoss = Math.max(0, towardText - BACKGROUND_CONTRAST_LIGHTNESS);
  // More contrast dims the art toward the most and fills the panels in front of it.
  const chosenDim = appearance.dim + contrastLoss * BACKGROUND_CONTRAST_DIM_PER_LIGHTNESS;
  const backdropDim = Math.min(
    BACKGROUND_DIM_PERCENT.max,
    Math.round(chosenDim + (BACKGROUND_DIM_PERCENT.max - chosenDim) * contrast),
  );
  const seeThrough = (percent: number) => (backdrop ? `${Math.round(percent + (100 - percent) * contrast)}%` : "100%");
  const headerAlpha = seeThrough(BACKGROUND_HEADER_OPACITY_PERCENT);
  const panelAlpha = seeThrough(BACKGROUND_PANEL_OPACITY_PERCENT);

  useLayoutEffect(() => {
    const root = document.documentElement.style;
    root.setProperty("--header-alpha", headerAlpha);
    root.setProperty("--panel-alpha", panelAlpha);
  }, [headerAlpha, panelAlpha]);

  const showGames = useCallback((next: GamesInFront) => {
    setGames((current) => (sameGame(current.page, next.page) && sameGame(current.home, next.home) ? current : next));
    setGamesKnown(true);
  }, []);

  const change = useCallback(
    (next: Partial<Appearance>, { gradual = false }: { gradual?: boolean } = {}) => {
      setAppearance((current) => ({ ...current, ...next }));
      for (const { key, save: savePart } of appearanceSaves(next)) {
        const waiting = pending.current.get(key);
        if (waiting) window.clearTimeout(waiting.timer);
        pending.current.delete(key);
        const saveNow = () => {
          pending.current.delete(key);
          savePart(save).catch(logFailure(`saving ${key}`));
        };
        if (gradual) pending.current.set(key, { saveNow, timer: window.setTimeout(saveNow, APPEARANCE_SAVE_DELAY_MS) });
        else saveNow();
      }
    },
    [save],
  );

  // A picture chosen before the background could follow the game stays, with
  // its dim and blur. Without one, a dim and blur set for a picture go back to
  // the defaults, as they leave the art too sharp behind the panels. A fresh
  // install saves nothing, so a restore can still bring the look of a backup.
  // Settings that could not be read decide nothing. It decides by the
  // settings as read at start, as the picture may be read after a change of
  // this run, and a source chosen in this run stays.
  const settleEarlierBackground = useEffectEvent((picture: string | null) => {
    const source = SETTINGS.backgroundSource.key;
    if (!read || startValues[source] !== undefined || values[source] !== undefined) return;
    if (picture) change({ source: "picture" });
    else if (
      startValues[SETTINGS.backgroundDim.key] !== undefined ||
      startValues[SETTINGS.backgroundBlur.key] !== undefined
    ) {
      change({ source: "game", dim: BACKGROUND_DIM_PERCENT.default, blur: BACKGROUND_BLUR_PX.default });
    }
  });

  // The core imports a picture off its lane of commands but removes it on
  // the lane, so a removal sent while an import runs would end first. Each
  // call of the picture waits for the one before it, so the last one wins.
  const lastPictureCall = useRef<Promise<unknown>>(Promise.resolve());
  const inTurn = useCallback(<T,>(call: () => Promise<T>): Promise<T> => {
    const sent = lastPictureCall.current.then(call);
    lastPictureCall.current = sent.catch(() => {});
    return sent;
  }, []);

  useEffect(() => {
    let cancelled = false;
    inTurn(() => api.getBackgroundImage())
      .then((picture) => {
        if (cancelled) return;
        setBackground(picture);
        settleEarlierBackground(picture);
      })
      .catch(logFailure("loading the background picture"));
    return () => {
      cancelled = true;
    };
  }, [inTurn]);

  const chooseBackground = useCallback(
    async (path: string) => {
      setBackground(await inTurn(() => api.setBackgroundImage(path)));
      change({ source: "picture" });
    },
    [change, inTurn],
  );

  const pickGameBackground = useCallback(
    async (gameId: string) => {
      setBackground(await inTurn(() => api.setBackgroundFromGame(gameId)));
      change({ source: "picture" });
    },
    [change, inTurn],
  );

  const clearBackground = useCallback(async () => {
    await inTurn(() => api.clearBackgroundImage());
    setBackground(null);
  }, [inTurn]);

  const value = useMemo<AppearanceState>(
    () => ({
      appearance,
      mode,
      accentHues: accentHues(appearance.accent),
      accent,
      gameAccent,
      background,
      backdrop,
      backdropDim,
      showGames,
      change,
      chooseBackground,
      pickGameBackground,
      clearBackground,
    }),
    [
      appearance,
      mode,
      accent,
      gameAccent,
      background,
      backdrop,
      backdropDim,
      showGames,
      change,
      chooseBackground,
      pickGameBackground,
      clearBackground,
    ],
  );

  return <AppearanceContext.Provider value={value}>{children}</AppearanceContext.Provider>;
}
