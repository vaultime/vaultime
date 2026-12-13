// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect } from "react";
import { act, cleanup, fireEvent, render, screen } from "@testing-library/react";
import { BrowserRouter, useNavigate } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { ENVIRONMENT_EVENT } from "@/lib/page-environment";
import { COMPACT_QUERY, MEDIUM_QUERY, useCompactWindow, useWindowClass } from "@/lib/window-class";
import { CompactFrame } from "@/test/compact-frame";
import { press, pressButton, where } from "@/test/compact-steps";
import { useFurthestPlace, useTabPlaces } from "./history";
import { PLACES, TABS } from "./places";
import { useGoToTab } from "./tab-link";
import { isTabPage, notePlace, parentOf, tabOf, tabPlace } from "./tabs";

/** Opens the frame at a path, as the first entry of the history, in place of any open before. */
function open(path: string, props: Parameters<typeof CompactFrame>[0] = {}) {
  cleanup();
  window.history.replaceState(null, "", path);
  render(
    <BrowserRouter>
      <CompactFrame {...props} />
    </BrowserRouter>,
  );
}

const back = () => act(() => window.history.back());

/** Sets what the Android app tells the page, as it does, an empty value removing it. */
function tell(values: Record<string, string>) {
  const root = document.documentElement.style;
  for (const [name, value] of Object.entries(values)) {
    if (value) root.setProperty(name, value);
    else root.removeProperty(name);
  }
  act(() => {
    window.dispatchEvent(new Event(ENVIRONMENT_EVENT));
  });
}
const page = (pathname: string, search = "") => ({ pathname, search, hash: "" });

describe("tabs", () => {
  it("count pages opened from them", () => {
    expect(tabOf("/library")).toBe("/library");
    expect(tabOf("/library/game-2")).toBe("/library");
    expect(tabOf("/stats/year")).toBe("/stats");
    expect(tabOf("/settings")).toBeNull();
    expect(tabOf("/librarything")).toBeNull();
  });

  it("know their own page", () => {
    // The same page with a filter or a place in it is not their own.
    expect(isTabPage(page("/library"))).toBe(true);
    expect(isTabPage(page("/library", "?favorites=1"))).toBe(false);
    expect(isTabPage({ pathname: "/journal", search: "", hash: "#week" })).toBe(false);
    expect(isTabPage(page("/library/game-2"))).toBe(false);
  });

  it("lead Up to each parent", () => {
    // A page of a tab leads to the tab, Cloud to Settings and the rest Home.
    expect(parentOf("/library/game-2")).toBe("/library");
    expect(parentOf("/cloud")).toBe("/settings");
    expect(parentOf("/settings")).toBe("/home");
  });

  it("forget replaced and later places", () => {
    // A page takes over its step and drops the places ahead of it.
    notePlace(page("/home"), 0);
    notePlace(page("/stats"), 1);
    notePlace(page("/library/game-2"), 2);
    expect([tabPlace("/home"), tabPlace("/stats")]).toEqual([0, 1]);
    notePlace(page("/journal"), 1);
    expect([tabPlace("/home"), tabPlace("/stats"), tabPlace("/journal")]).toEqual([0, undefined, 1]);
    notePlace(page("/home"), 0);
    expect(tabPlace("/journal")).toBeUndefined();
  });
});

describe("the tab bar", () => {
  it("marks the tab in front", () => {
    // A page opened from a tab marks that tab too.
    open("/home");
    expect(screen.getByRole("link", { name: "Home" }).getAttribute("aria-current")).toBe("page");
    press("Library");
    press("Open a game");
    // The page of a game is not the tab's own page, only opened from it.
    expect(screen.getByRole("link", { name: "Library" }).getAttribute("aria-current")).toBe("true");
    expect(screen.getByRole("link", { name: "Home" }).getAttribute("aria-current")).toBeNull();
  });

  it("replaces one tab with another", () => {
    // Home stays one step back that way.
    open("/home");
    press("Journal");
    press("Stats");
    press("Library");
    expect(where()).toBe("/library at 1");
    back();
    expect(where()).toBe("/home at 0");
  });

  it("goes back to its page", () => {
    // The history still holds the page of the tab.
    open("/home");
    press("Library");
    press("Open a game");
    press("Home");
    expect(where()).toBe("/home at 0");
  });

  it("returns after other tab link", () => {
    // A link led to the page of another tab first.
    open("/home");
    press("Stats");
    press("Open a day");
    expect(where()).toBe("/journal?day=2026-11-20 at 2");
    press("Stats");
    expect(where()).toBe("/stats at 1");
    back();
    expect(where()).toBe("/home at 0");
  });

  it("returns from its deeper page", () => {
    // A page of its own leads back to the first page of the tab.
    open("/home");
    press("Stats");
    press("Open the year");
    press("Stats");
    expect(where()).toBe("/stats at 1");
  });

  it("replaces its filtered view", () => {
    // The history holds no other entry of the page.
    open("/home");
    press("Open favorites");
    press("Library");
    expect(where()).toBe("/library at 1");
    back();
    expect(where()).toBe("/home at 0");
  });

  it("replaces its deeper page", () => {
    // The history holds no other entry of the page.
    open("/home");
    press("Open a game");
    press("Library");
    expect(where()).toBe("/library at 1");
  });

  it("keeps other tab page behind", () => {
    open("/home");
    press("Library");
    press("Open a game");
    press("Journal");
    expect(where()).toBe("/journal at 3");
    back();
    expect(where()).toBe("/library/game-2 at 2");
  });

  it("opens Home anew when missing", () => {
    // It takes the place of the page of another tab.
    open("/journal");
    press("Home");
    expect(where()).toBe("/home at 0");
    open("/library/game-2");
    press("Home");
    expect(where()).toBe("/home at 1");
  });

  it("gives way to the keyboard", () => {
    open("/journal");
    tell({ "--keyboard": "300.00px" });
    expect(screen.queryByRole("navigation", { name: "Main" })).toBeNull();
    tell({ "--keyboard": "0.00px" });
    expect(screen.getByRole("link", { name: "Journal" }).getAttribute("aria-current")).toBe("page");
    tell({ "--keyboard": "" });
  });

  it("scrolls its own page up", () => {
    // The page of the tab is not opened again.
    const onReselect = vi.fn();
    open("/journal", { onReselect });
    const before = window.history.state;
    press("Journal");
    expect(onReselect).toHaveBeenCalledOnce();
    expect(window.history.state).toBe(before);
  });
});

/** Buttons that go to a tab's page as the keys of the tabs do. */
function TabKeys({ onTop }: { onTop: () => void }) {
  const goToTab = useGoToTab(onTop);
  return TABS.map(({ place }) => {
    const to = PLACES.find((each) => each.id === place)!.to;
    return (
      <button key={to} type="button" onClick={() => goToTab(to)}>
        {`Key ${to}`}
      </button>
    );
  });
}

describe("the keys of the tabs", () => {
  function openWithKeys(path: string, onTop = () => {}) {
    cleanup();
    window.history.replaceState(null, "", path);
    render(
      <BrowserRouter>
        <CompactFrame />
        <TabKeys onTop={onTop} />
      </BrowserRouter>,
    );
  }

  it("follow the history like tabs", () => {
    openWithKeys("/home");
    pressButton("Key /library");
    press("Open a game");
    pressButton("Key /journal");
    expect(where()).toBe("/journal at 3");
    pressButton("Key /stats");
    expect(where()).toBe("/stats at 3");
    pressButton("Key /home");
    expect(where()).toBe("/home at 0");
  });

  it("scroll their page to top", () => {
    const onTop = vi.fn();
    openWithKeys("/journal", onTop);
    const before = window.history.state;
    pressButton("Key /journal");
    expect(onTop).toHaveBeenCalledOnce();
    expect(window.history.state).toBe(before);
  });
});

describe("the app bar", () => {
  it("offers Settings or Up", () => {
    // Settings shows on the page of a tab, Up on the pages opened from one.
    open("/journal");
    expect(screen.queryByRole("button", { name: "Up" })).toBeNull();
    expect(screen.queryByRole("link", { name: "Cloud backup" })).toBeNull();
    press("Settings");
    expect(where()).toBe("/settings at 1");
    expect(screen.queryByRole("link", { name: "Settings" })).toBeNull();
    pressButton("Up");
    expect(where()).toBe("/journal at 0");
  });

  it("offers Cloud with cloud backup", () => {
    // As the rail does, it shows beside Settings.
    open("/home", { cloud: true });
    press("Cloud backup");
    expect(where()).toBe("/cloud at 1");
    pressButton("Up");
    expect(where()).toBe("/home at 0");
  });

  it("leads Up to the tab", () => {
    // Nothing came before the page in the history.
    open("/library/game-2");
    pressButton("Up");
    expect(where()).toBe("/library at 0");
  });

  it("names page once title scrolls", async () => {
    // The title scrolled up under the bar.
    open("/journal");
    const heading = screen.getByRole("heading", { name: "Page /journal" });
    const bar = document.querySelector("main > div")!;
    vi.spyOn(bar, "getBoundingClientRect").mockReturnValue({ bottom: 56 } as DOMRect);
    const below = vi.spyOn(heading, "getBoundingClientRect").mockReturnValue({ bottom: 120 } as DOMRect);
    const scroll = async () => {
      fireEvent.scroll(document.querySelector("main")!);
      await act(() => new Promise(requestAnimationFrame));
    };
    await scroll();
    expect(bar.textContent).not.toContain("Page /journal");
    below.mockReturnValue({ bottom: 40 } as DOMRect);
    await scroll();
    expect(bar.textContent).toContain("Page /journal");
  });
});

describe("the reach of the history", () => {
  it("reaches a bar shown later", () => {
    // The shell follows every page, also while no bar shows.
    window.history.replaceState(null, "", "/home");
    let go: ReturnType<typeof useNavigate> = () => {};
    function Shell({ bar }: { bar: boolean }) {
      useTabPlaces();
      const navigate = useNavigate();
      useEffect(() => {
        go = navigate;
      });
      return bar ? <Bar /> : null;
    }
    function Bar() {
      return <output aria-label="Furthest">{useFurthestPlace()}</output>;
    }
    const { rerender } = render(
      <BrowserRouter>
        <Shell bar={false} />
      </BrowserRouter>,
    );
    act(() => void go("/journal"));
    act(() => void go("/stats"));
    back();
    rerender(
      <BrowserRouter>
        <Shell bar />
      </BrowserRouter>,
    );
    expect(screen.getByRole("status", { name: "Furthest" }).textContent).toBe("2");
    // Opening a page drops what was ahead.
    back();
    act(() => void go("/library"));
    expect(screen.getByRole("status", { name: "Furthest" }).textContent).toBe("1");
    cleanup();
  });
});

describe("the window class", () => {
  let matches = false;
  let medium = false;
  const listeners = new Set<() => void>();
  beforeEach(() => {
    vi.spyOn(window, "matchMedia").mockImplementation(
      (query) =>
        ({
          matches: (query === COMPACT_QUERY && matches) || (query === MEDIUM_QUERY && medium),
          addEventListener: (_: string, listener: () => void) => listeners.add(listener),
          removeEventListener: (_: string, listener: () => void) => listeners.delete(listener),
        }) as unknown as MediaQueryList,
    );
  });
  afterEach(() => {
    matches = false;
    medium = false;
    listeners.clear();
  });

  function Shell() {
    return <p>{useCompactWindow() ? "compact" : "wide"}</p>;
  }

  it("follows window and lets go", () => {
    // The window crosses the compact line, and unmounting removes the listener.
    const { unmount } = render(<Shell />);
    expect(screen.getByText("wide")).toBeTruthy();
    matches = true;
    act(() => listeners.forEach((listener) => listener()));
    expect(screen.getByText("compact")).toBeTruthy();
    unmount();
    expect(listeners.size).toBe(0);
  });

  it("matches phone sized windows", () => {
    // Such a window is narrower than a phone held upright or lower than one held across.
    expect(COMPACT_QUERY).toBe("(max-width: 599px), (max-height: 479px)");
  });

  it("reads size Android tells", () => {
    // Android tells it without the keyboard, so typing keeps the shell.
    function Class() {
      return <p>{useWindowClass()}</p>;
    }
    // A tablet held across, which the keyboard made lower than a phone held across.
    matches = true;
    render(<Class />);
    tell({ "--window-width": "1280.00px", "--window-height": "800.00px" });
    expect(screen.getByText("expanded")).toBeTruthy();
    tell({ "--window-width": "800.00px", "--window-height": "1232.00px" });
    expect(screen.getByText("medium")).toBeTruthy();
    tell({ "--window-width": "915.00px", "--window-height": "412.00px" });
    expect(screen.getByText("compact")).toBeTruthy();
    // Before the window is laid out it tells no size, and the window's own decides.
    matches = false;
    tell({ "--window-width": "0.00px", "--window-height": "0.00px" });
    expect(screen.getByText("expanded")).toBeTruthy();
    tell({ "--window-width": "", "--window-height": "" });
  });

  it("takes narrow windows as medium", () => {
    // Such a window is too narrow for the desktop shell, unless it is compact.
    expect(MEDIUM_QUERY).toBe("(max-width: 839px)");
    function Class() {
      return <p>{useWindowClass()}</p>;
    }
    render(<Class />);
    expect(screen.getByText("expanded")).toBeTruthy();
    medium = true;
    act(() => listeners.forEach((listener) => listener()));
    expect(screen.getByText("medium")).toBeTruthy();
    matches = true;
    act(() => listeners.forEach((listener) => listener()));
    expect(screen.getByText("compact")).toBeTruthy();
  });
});
