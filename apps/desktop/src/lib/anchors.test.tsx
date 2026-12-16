// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { afterEach, describe, expect, it, vi } from "vitest";
import { holdInView, PAGE_ID } from "./anchors";

/**
 * A page whose part reports each growth to the hold, and a target the page
 * scrolls to `at`, as a jump puts it there, with a growth that moves it.
 */
function page() {
  const resized: (() => void)[] = [];
  vi.stubGlobal(
    "ResizeObserver",
    class {
      private readonly report: () => void;
      constructor(report: () => void) {
        this.report = report;
      }
      observe() {
        resized.push(this.report);
      }
      disconnect() {
        resized.splice(0, resized.length);
      }
    },
  );
  const scroller = document.createElement("main");
  scroller.id = PAGE_ID;
  const target = document.createElement("article");
  scroller.append(target);
  document.body.append(scroller);
  let at = 400;
  target.scrollIntoView = vi.fn(() => {
    scroller.scrollTop = at;
  });
  return {
    scroller,
    target,
    grow(to: number) {
      at = to;
      resized.forEach((report) => report());
    },
    scroll(to: number) {
      scroller.scrollTop = to;
      scroller.dispatchEvent(new Event("scroll"));
    },
  };
}

afterEach(() => {
  document.body.replaceChildren();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

describe("holding a jump in view", () => {
  it("ends on a scroll it did not make", () => {
    const { scroller, target, grow, scroll } = page();
    const release = holdInView(target, { block: "center" });
    expect(scroller.scrollTop).toBe(400);
    // Its own scroll keeps the hold, as content that grows above the target moves it.
    scroll(400);
    grow(450);
    expect(scroller.scrollTop).toBe(450);
    // A drag of the scrollbar moves the page with no wheel, touch, pointer or key of its own.
    scroll(200);
    grow(500);
    expect(scroller.scrollTop).toBe(200);
    release();
  });

  it("keeps a smooth scroll on its way", () => {
    vi.useFakeTimers();
    const { scroller, target, grow, scroll } = page();
    holdInView(target, { block: "center", behavior: "smooth" });
    // The page sets out from the top and stands between it and the target as it goes.
    expect(scroller.scrollTop).toBe(0);
    scroll(250);
    vi.runAllTimers();
    expect(scroller.scrollTop).toBe(400);
    grow(450);
    vi.runAllTimers();
    expect(scroller.scrollTop).toBe(450);
    // A step back on the way is the player's.
    grow(600);
    scroll(420);
    const placed = vi.mocked(target.scrollIntoView).mock.calls.length;
    grow(700);
    expect(target.scrollIntoView).toHaveBeenCalledTimes(placed);
  });

  it("ends on the player's wheel", () => {
    const { scroller, target, grow } = page();
    holdInView(target, { block: "start" });
    scroller.dispatchEvent(new Event("wheel"));
    grow(450);
    expect(scroller.scrollTop).toBe(400);
  });
});
