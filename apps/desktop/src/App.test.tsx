// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen, waitFor } from "@testing-library/react";
import { matchPath, MemoryRouter } from "react-router";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { App } from "@/App";
import { AppProviders } from "@/AppProviders";
import { PLACES, ROUTES } from "@/features/shell/pages";

// Pages and the sample data draw art on canvases, which happy-dom leaves
// without a drawing context. One that draws nothing is enough here.
function blankContext(canvas: HTMLCanvasElement) {
  const fixed: Record<PropertyKey, unknown> = {
    canvas,
    measureText: (text: string) => ({ width: text.length * 6 }),
    getImageData: (_x: number, _y: number, width: number, height: number) => ({
      data: new Uint8ClampedArray(Math.max(1, width * height) * 4),
      width,
      height,
    }),
    createLinearGradient: () => ({ addColorStop() {} }),
    createRadialGradient: () => ({ addColorStop() {} }),
    createPattern: () => ({}),
  };
  return new Proxy(fixed, {
    get: (target, key) => (key in target ? target[key] : () => {}),
    set: (target, key, value) => {
      target[key] = value;
      return true;
    },
  });
}

beforeAll(async () => {
  HTMLCanvasElement.prototype.getContext = function getContext(this: HTMLCanvasElement) {
    return blankContext(this);
  } as never;
  HTMLCanvasElement.prototype.toDataURL = () => "data:image/png;base64,";
  // Titles fit themselves again once the fonts are in, which happy-dom has none of.
  Object.defineProperty(document, "fonts", { value: { ready: Promise.resolve() }, configurable: true });
  // The sample data and the core's commands of the browser preview.
  await import("@/dev/mock-ipc");
});

function open(path: string) {
  return render(
    <MemoryRouter initialEntries={[path]}>
      <AppProviders>
        <App />
      </AppProviders>
    </MemoryRouter>,
  );
}

/** A page of each route, with a text it shows. */
const OPENED: [string, string][] = [
  ["/home", "Active share"],
  ["/library", "All games"],
  ["/library/game-2", "Sessions"],
  ["/journal", "Journal"],
  ["/stats", "Longest streak"],
  ["/stats/year", "^Your \\d{4}$"],
  ["/settings", "Tracking"],
  ["/cloud", "Cloud"],
];

const routeOf = (path: string) => ROUTES.find((route) => matchPath(`/${route.path}`, path.split("?")[0]));

describe("the list of pages", () => {
  it("leads every place to a route", () => {
    expect(PLACES.filter((place) => !routeOf(place.to)).map((place) => place.id)).toEqual([]);
    expect(new Set(PLACES.map((place) => place.id)).size).toBe(PLACES.length);
  });

  it("has every route opened below", () => {
    const opened = new Set(OPENED.map(([path]) => routeOf(path)));
    expect(ROUTES.filter((route) => !opened.has(route)).map((route) => route.path)).toEqual([]);
  });
});

describe("every page", () => {
  it.each(OPENED)("%s renders with the sample data", { timeout: 20_000 }, async (path, text) => {
    const errors = vi.spyOn(console, "error");
    open(path);
    expect((await screen.findAllByText(new RegExp(text), undefined, { timeout: 8000 })).length).toBeGreaterThan(0);
    await waitFor(() => expect(screen.queryByText(/did not load/)).toBeNull());
    expect(errors).not.toHaveBeenCalled();
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});
