// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { contrastLevel, ENVIRONMENT_EVENT, useContrast } from "./page-environment";

/** Sets what the Android app tells the page and says so, an empty value removing it. */
function tell(name: string, value: string) {
  if (value) document.documentElement.style.setProperty(name, value);
  else document.documentElement.style.removeProperty(name);
  act(() => {
    window.dispatchEvent(new Event(ENVIRONMENT_EVENT));
  });
}

describe("the contrast the system asks for", () => {
  afterEach(() => {
    document.documentElement.style.removeProperty("--os-contrast");
    vi.restoreAllMocks();
  });

  it("follows Android contrast level", () => {
    // The level Android tells stays between none and all.
    const { result } = renderHook(() => useContrast());
    expect(result.current).toBe(0);
    tell("--os-contrast", "0.50");
    expect(result.current).toBe(0.5);
    tell("--os-contrast", "1.40");
    expect(result.current).toBe(1);
    tell("--os-contrast", "-0.50");
    expect(result.current).toBe(0);
    tell("--os-contrast", "");
    expect(result.current).toBe(0);
  });

  it("full contrast when system asks", () => {
    // The system asks for more through its media query.
    const listeners = new Set<() => void>();
    let more = false;
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query) =>
        ({
          matches: query === "(prefers-contrast: more)" && more,
          addEventListener: (_: string, listener: () => void) => listeners.add(listener),
          removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
        }) as unknown as MediaQueryList,
    );
    const { result, unmount } = renderHook(() => useContrast());
    tell("--os-contrast", "0.20");
    expect(result.current).toBe(0.2);
    more = true;
    act(() => listeners.forEach((listener) => listener()));
    expect(result.current).toBe(1);
    unmount();
    expect(listeners.size).toBe(0);
  });

  it("answers without media queries", () => {
    vi.spyOn(window, "matchMedia").mockImplementation(() => {
      throw new Error("no media queries");
    });
    tell("--os-contrast", "0.75");
    expect(contrastLevel()).toBe(0.75);
  });
});
