// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { windowPainted, windowShowWaiting } from "./tauri";
import { usePaintReport } from "./window-paint";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("./tauri", () => ({
  windowShowWaiting: vi.fn(async () => null),
  windowPainted: vi.fn(async () => {}),
}));

/** Frames the page would draw, run by hand. */
let frames: FrameRequestCallback[] = [];

function drawFrame() {
  const due = frames;
  frames = [];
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
    frames = [];
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => frames.push(callback));
    vi.stubGlobal("cancelAnimationFrame", () => {});
    vi.mocked(windowShowWaiting).mockReset().mockResolvedValue(null);
    vi.mocked(windowPainted).mockReset().mockResolvedValue();
  });

  afterEach(() => {
    vi.unstubAllGlobals();
    setVisibility("visible");
  });

  it("answers after two frames", async () => {
    vi.mocked(windowShowWaiting).mockResolvedValue(3);
    renderHook(() => usePaintReport());
    await waitFor(() => expect(frames).toHaveLength(1));
    drawFrame();
    expect(windowPainted).not.toHaveBeenCalled();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(3);
  });

  it("asks once back on screen", async () => {
    // The window waits in the tray, its webview hidden.
    setVisibility("hidden");
    renderHook(() => usePaintReport());
    expect(windowShowWaiting).not.toHaveBeenCalled();
    vi.mocked(windowShowWaiting).mockResolvedValue(7);
    setVisibility("visible");
    await waitFor(() => expect(frames).toHaveLength(1));
    drawFrame();
    drawFrame();
    expect(windowPainted).toHaveBeenCalledExactlyOnceWith(7);
  });

  it("answers no show that waits", async () => {
    renderHook(() => usePaintReport());
    await waitFor(() => expect(windowShowWaiting).toHaveBeenCalledOnce());
    drawFrame();
    expect(frames).toHaveLength(0);
    expect(windowPainted).not.toHaveBeenCalled();
  });

  it("stays quiet once gone", async () => {
    vi.mocked(windowShowWaiting).mockResolvedValue(2);
    const { unmount } = renderHook(() => usePaintReport());
    await waitFor(() => expect(frames).toHaveLength(1));
    unmount();
    drawFrame();
    drawFrame();
    expect(windowPainted).not.toHaveBeenCalled();
  });
});
