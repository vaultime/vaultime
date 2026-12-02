// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { matchPath, MemoryRouter } from "react-router";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { App } from "@/App";
import { AppProviders } from "@/AppProviders";
import { SAMPLE_PAGES } from "@/dev/sample-pages";
import { PLACES, ROUTES } from "@/features/shell/pages";
import { COUNTED_ON_ANDROID } from "@/lib/launchers";
import { COMPACT_QUERY } from "@/lib/window-class";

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
  // The sample data and the core's commands of the browser preview, with the
  // last two games picked among a phone's apps.
  window.history.replaceState(null, "", "/?android=1");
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

const routeOf = (path: string) => ROUTES.find((route) => matchPath(`/${route.path}`, path.split("?")[0]));

describe("the list of pages", () => {
  it("leads every place to a route", () => {
    expect(PLACES.filter((place) => !routeOf(place.to)).map((place) => place.id)).toEqual([]);
    expect(new Set(PLACES.map((place) => place.id)).size).toBe(PLACES.length);
  });

  it("has every route opened below", () => {
    const opened = new Set(SAMPLE_PAGES.map(([path]) => routeOf(path)));
    expect(ROUTES.filter((route) => !opened.has(route)).map((route) => route.path)).toEqual([]);
  });
});

describe("every page", () => {
  it.each(SAMPLE_PAGES)("%s renders with the sample data", { timeout: 20_000 }, async (path, text) => {
    const errors = vi.spyOn(console, "error");
    open(path);
    expect((await screen.findAllByText(new RegExp(text), undefined, { timeout: 8000 })).length).toBeGreaterThan(0);
    await waitFor(() => expect(screen.queryByText(/did not load/)).toBeNull());
    expect(errors).not.toHaveBeenCalled();
  });
});

describe("a game picked among a phone's apps", () => {
  it("has no folder to scan and says how it counts", { timeout: 20_000 }, async () => {
    open("/library/game-6");
    expect(await screen.findByText(COUNTED_ON_ANDROID, undefined, { timeout: 8000 })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Scan folder" })).toBeNull();
    expect(screen.queryByText(/No program set/)).toBeNull();
  });
});

describe("a window crossing into the compact shell", () => {
  it("keeps the page and what was typed in it", { timeout: 20_000 }, async () => {
    let compact = false;
    const listeners = new Set<() => void>();
    const real = window.matchMedia.bind(window);
    vi.spyOn(window, "matchMedia").mockImplementation((query) =>
      query === COMPACT_QUERY
        ? ({
            get matches() {
              return compact;
            },
            addEventListener: (_: string, listener: () => void) => listeners.add(listener),
            removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
          } as unknown as MediaQueryList)
        : real(query),
    );
    const cross = (to: boolean) =>
      act(() => {
        compact = to;
        listeners.forEach((listener) => listener());
      });

    open("/library");
    const field = await screen.findByLabelText("Find a game", undefined, { timeout: 8000 });
    fireEvent.change(field, { target: { value: "Kessler" } });
    expect(screen.getByRole("contentinfo", { name: "Live session" })).toBeTruthy();

    cross(true);
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
    expect(screen.getByRole("link", { name: "Library" }).getAttribute("aria-current")).toBe("page");
    expect(screen.getByLabelText("Find a game")).toBe(field);
    expect((screen.getByLabelText("Find a game") as HTMLInputElement).value).toBe("Kessler");

    // The search fills the window, and a tap on its row lands in the field, not on Close.
    fireEvent.click(screen.getByRole("button", { name: "Search games, pages and settings" }));
    const search = await screen.findByRole("dialog", { name: "Command palette" });
    fireEvent.click(screen.getByLabelText("Search games, pages and actions").closest("label")!);
    expect(search.hasAttribute("data-open")).toBe(true);
    fireEvent.click(screen.getByRole("button", { name: "Close the search" }));
    await waitFor(() => expect(screen.queryByRole("dialog", { name: "Command palette" })).toBeNull());

    cross(false);
    expect(screen.getByRole("contentinfo", { name: "Live session" })).toBeTruthy();
    expect(screen.getByLabelText("Find a game")).toBe(field);
  });
});

afterEach(() => {
  vi.restoreAllMocks();
});
