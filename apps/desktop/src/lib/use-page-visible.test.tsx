// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SHOWN_CHECK_MIN_MS } from "./constants";
import { useOnShown } from "./use-page-visible";

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

describe("a check each time the window shows", () => {
  beforeEach(() => {
    vi.useFakeTimers();
  });

  afterEach(() => {
    vi.useRealTimers();
    setVisibility("visible");
  });

  it("runs when window shows again", () => {
    // It runs at most every SHOWN_CHECK_MIN_MS and never at start.
    const run = vi.fn();
    renderHook(() => useOnShown(run));
    expect(run).not.toHaveBeenCalled();

    setVisibility("hidden");
    vi.advanceTimersByTime(SHOWN_CHECK_MIN_MS / 2);
    setVisibility("visible");
    expect(run).not.toHaveBeenCalled();

    setVisibility("hidden");
    vi.advanceTimersByTime(SHOWN_CHECK_MIN_MS);
    setVisibility("visible");
    expect(run).toHaveBeenCalledOnce();
  });

  it("runs on focus regained", () => {
    // The window stayed visible behind a game.
    const run = vi.fn();
    renderHook(() => useOnShown(run));
    vi.advanceTimersByTime(SHOWN_CHECK_MIN_MS);
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(run).toHaveBeenCalledOnce();
    // Clicking around in the window checks no more often.
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(run).toHaveBeenCalledOnce();
  });

  it("runs when tray window shows", () => {
    // The window started in the tray.
    setVisibility("hidden");
    const run = vi.fn();
    renderHook(() => useOnShown(run));
    vi.advanceTimersByTime(3 * SHOWN_CHECK_MIN_MS);
    setVisibility("visible");
    expect(run).toHaveBeenCalledOnce();
  });
});
