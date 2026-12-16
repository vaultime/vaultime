// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Opens every route on the sample data of dev/mock-ipc.ts and fails on a
// logged error or a route that the list of sample pages leaves out.

import { act, fireEvent, screen, waitFor } from "@testing-library/react";
import { matchPath } from "react-router";
import { afterEach, beforeAll, describe, expect, it, vi } from "vitest";
import { SAMPLE_PAGES } from "@/dev/sample-pages";
import { ROUTES } from "@/features/shell/pages";
import { PLACES } from "@/features/shell/places";
import { COUNTED_ON_ANDROID } from "@/lib/launchers";
import { pausesWhenUnused } from "@/lib/tauri";
import { COMPACT_QUERY } from "@/lib/window-class";
import { loadSampleData, openApp as open } from "@/test/app";
import { settle } from "@/test/waits";

// The last two games of the sample are picked among a phone's apps.
beforeAll(() => loadSampleData("?android=1"));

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
    // The page's reads have come back, so a failed one shows by now.
    await settle();
    expect(screen.queryAllByText(/did not load|could not be read|could not read/).map((line) => line.textContent)).toEqual([]);
    // An empty one only waits for what it may have to say.
    const alerts = screen.queryAllByRole("alert").map((line) => line.textContent);
    expect(alerts.filter((text) => text !== "")).toEqual([]);
    expect(errors).not.toHaveBeenCalled();
  });
});

describe("the texts of the sample pages", () => {
  it("are their pages' own", { timeout: 20_000 }, async () => {
    // On another page, the rail, the tabs and the bars show none of them.
    open("/settings");
    await screen.findAllByText(/Appearance/, undefined, { timeout: 8000 });
    await settle();
    const elsewhere = SAMPLE_PAGES.filter(([path]) => path !== "/settings");
    expect(elsewhere.filter(([, text]) => screen.queryAllByText(new RegExp(text)).length > 0)).toEqual([]);
  });
});

describe("a phone of the sample data", () => {
  // So the layout checks measure the line on Home that says so.
  it("may be paused by Android", async () => {
    expect(await pausesWhenUnused()).toBe(true);
  });
});

describe("home with the sample data", () => {
  // So the layout checks measure the line, as the laptop's backups came in.
  it("shows another device's line", { timeout: 20_000 }, async () => {
    open("/home");
    expect(await screen.findByText(/^Play from Laptop up to/, undefined, { timeout: 8000 })).toBeTruthy();
  });
});

describe("a game picked among a phone's apps", () => {
  it("offers no folder to scan", { timeout: 20_000 }, async () => {
    // It says how its play is counted and asks for no program.
    open("/library/game-6");
    expect(await screen.findByText(COUNTED_ON_ANDROID, undefined, { timeout: 8000 })).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Scan folder" })).toBeNull();
    expect(screen.queryByText(/No program set/)).toBeNull();
  });
});

describe("a window crossing into the compact shell", () => {
  it("keeps page and typed text", { timeout: 20_000 }, async () => {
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
    fireEvent.click(screen.getByRole("button", { name: "Search games, notes and pages" }));
    const search = await screen.findByRole("dialog", { name: "Command palette" });
    fireEvent.click(screen.getByLabelText("Search games, notes, pages and actions").closest("label")!);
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
