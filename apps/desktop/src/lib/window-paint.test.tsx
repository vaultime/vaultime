// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { WINDOW_WAIT_EVENT } from "./constants";
import { windowPainted, windowShowWaiting } from "./tauri";
import { noteSight, usePageVisible } from "./use-page-visible";
import { usePaintReport } from "./window-paint";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("./tauri", () => ({
  windowShowWaiting: vi.fn(async () => null),
  windowPainted: vi.fn(async () => {}),
}));

/** What the core's events reach, by event, and the build the page runs in. */
const core = vi.hoisted(() => ({
  heard: new Map<string, () => void>(),
  // Holds `listen` until a test lets it go, none when it goes at once.
  listening: null as Promise<void> | null,
  paintsHidden: false,
}));
vi.mock("./platform", async (original) => ({
  ...(await original<object>()),
  get PAINTS_HIDDEN() {
    return core.paintsHidden;
  },
  listen: vi.fn(async (event: string, handler: () => void) => {
    await core.listening;
    core.heard.set(event, handler);
    return () => core.heard.delete(event);
  }),
}));

/** A show the page paints for, in sight unless `away`. */
const wait = (show: number, away = false) => ({ show, away });

/** An answer of the core that comes once the test gives it. */
function later<T>() {
  let give!: (value: T) => void;
  let refuse!: (error: unknown) => void;
  const promise = new Promise<T>((resolve, reject) => {
    give = resolve;
    refuse = reject;
  });
  return { promise, give, refuse };
}

/** Frames the page would draw, by request, run by hand. */
let frames = new Map<number, FrameRequestCallback>();
let nextFrame = 0;

function drawFrame() {
  const due = [...frames.values()];
  frames = new Map();
  act(() => {
    for (const callback of due) callback(performance.now());
  });
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

describe("the page's paint for a show", () => {
  beforeEach(() => {
    frames = new Map();
    core.listening = null;
    core.paintsHidden = false;
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => {
      frames.set(++nextFrame, callback);
      return nextFrame;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => frames.delete(id));
    vi.mocked(windowShowWaiting).mockReset().mockResolvedValue(null);
    vi.mocked(windowPainted).mockReset().mockResolvedValue();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    setVisibility("visible");
    noteSight("here");
  });

  it("answers after two frames", async () => {
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(3));
    renderHook(() => usePaintReport());
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(frames.size).toBe(1));
    drawFrame();
    expect(windowPainted).not.toHaveBeenCalled();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(3);
  });

  it("asks once back on screen", async () => {
    // The window waits in the tray, its webview hidden.
    setVisibility("hidden");
    renderHook(() => usePaintReport());
    await waitFor(() => expect(core.heard.has(WINDOW_WAIT_EVENT)).toBe(true));
    expect(windowShowWaiting).not.toHaveBeenCalled();
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(7));
    setVisibility("visible");
    await waitFor(() => expect(frames.size).toBe(1));
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(7);
  });

  it("answers no show that waits", async () => {
    renderHook(() => usePaintReport());
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalledTimes(2));
    drawFrame();
    expect(frames.size).toBe(0);
    expect(windowPainted).not.toHaveBeenCalled();
  });

  it("holds the page out of sight", async () => {
    // A start in the tray, whose page paints its first frame unseen.
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(1, true));
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(frames.size).toBe(1));
    expect(result.current).toBe(false);
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(1);
  });

  it("asks again once told", async () => {
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(1, true));
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(core.heard.has(WINDOW_WAIT_EVENT)).toBe(true));
    await waitFor(() => expect(frames.size).toBe(1));
    // The player opens the window before the first frame came.
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(2));
    act(() => core.heard.get(WINDOW_WAIT_EVENT)?.());
    await waitFor(() => expect(result.current).toBe(true));
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledWith(2);
  });

  it("asks again once listening", async () => {
    // A show takes the start's wait over before the page listens.
    const listened = later<void>();
    core.listening = listened.promise;
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(1, true));
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(frames.size).toBe(1));
    expect(result.current).toBe(false);
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(2));
    await act(async () => listened.give());
    await waitFor(() => expect(result.current).toBe(true));
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(2);
  });

  it("drops an older answer", async () => {
    const first = later<{ show: number; away: boolean }>();
    const second = later<{ show: number; away: boolean }>();
    vi.mocked(windowShowWaiting).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalledTimes(2));
    // The second question comes back first.
    await act(async () => second.give(wait(2)));
    await act(async () => first.give(wait(1, true)));
    expect(result.current).toBe(true);
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(2);
  });

  it("drops an older failure", async () => {
    core.paintsHidden = true;
    const first = later<{ show: number; away: boolean }>();
    const second = later<{ show: number; away: boolean }>();
    vi.mocked(windowShowWaiting).mockReturnValueOnce(first.promise).mockReturnValueOnce(second.promise);
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalledTimes(2));
    await act(async () => second.give(wait(1, true)));
    await act(async () => first.refuse(new Error("gone")));
    expect(result.current).toBe(false);
  });

  it("hides while it asks", async () => {
    // Windows, where the webview may be awake in a hidden window.
    core.paintsHidden = true;
    const asked = later<null>();
    vi.mocked(windowShowWaiting).mockReturnValue(asked.promise);
    const { result } = renderHook(() => {
      usePaintReport();
      return usePageVisible();
    });
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalled());
    expect(result.current).toBe(false);
    await act(async () => asked.give(null));
    expect(result.current).toBe(true);
  });

  it("stays quiet once gone", async () => {
    vi.mocked(windowShowWaiting).mockResolvedValue(wait(2));
    const { unmount } = renderHook(() => usePaintReport());
    await waitFor(() => expect(frames.size).toBe(1));
    unmount();
    drawFrame();
    drawFrame();
    expect(windowPainted).not.toHaveBeenCalled();
  });
});
