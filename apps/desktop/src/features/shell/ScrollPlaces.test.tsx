// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useRef } from "react";
import { act, render, screen } from "@testing-library/react";
import { MemoryRouter, useNavigate } from "react-router";
import { afterAll, beforeAll, describe, expect, it } from "vitest";
import { ScrollPlaces } from "./ScrollPlaces";

let go: ReturnType<typeof useNavigate> = () => {};

/** The shell's scroller around the page. */
function Shell() {
  const scroller = useRef<HTMLElement>(null);
  const navigate = useNavigate();
  useEffect(() => {
    go = navigate;
  });
  return (
    <main ref={scroller} aria-label="Page">
      <ScrollPlaces scroller={scroller} />
    </main>
  );
}

function scrollTo(top: number) {
  const area = screen.getByRole("main", { name: "Page" });
  area.scrollTop = top;
  area.dispatchEvent(new Event("scroll"));
}

const place = () => screen.getByRole("main", { name: "Page" }).scrollTop;

describe("the places of the pages", () => {
  const browsers = HTMLElement.prototype.scrollTo;
  afterAll(() => {
    HTMLElement.prototype.scrollTo = browsers;
  });
  beforeAll(() => {
    // As a browser does, it reports the scroll, here at once, while the page
    // left still listens.
    HTMLElement.prototype.scrollTo = function (this: HTMLElement, options?: ScrollToOptions | number) {
      this.scrollTop = typeof options === "object" ? (options.top ?? 0) : 0;
      this.dispatchEvent(new Event("scroll"));
    } as typeof HTMLElement.prototype.scrollTo;
  });

  it("restores the place left", () => {
    // A page opened anew starts at its top.
    render(
      <MemoryRouter initialEntries={["/library"]}>
        <Shell />
      </MemoryRouter>,
    );
    scrollTo(900);
    act(() => void go("/library/game-2"));
    expect(place()).toBe(0);
    scrollTo(300);
    act(() => void go(-1));
    expect(place()).toBe(900);
    act(() => void go(1));
    expect(place()).toBe(300);
    // A page opened anew starts at the top, though the same page was left lower before.
    act(() => void go("/library"));
    expect(place()).toBe(0);
  });

  it("keeps place for same page", () => {
    // Back returns to it from another query, and a dialog or an anchor keeps it.
    render(
      <MemoryRouter initialEntries={["/library"]}>
        <Shell />
      </MemoryRouter>,
    );
    scrollTo(2000);
    act(() => void go("/library?favorites=1"));
    expect(place()).toBe(0);
    act(() => void go(-1));
    expect(place()).toBe(2000);

    act(() => void go("/library?discover=1", { replace: true }));
    expect(place()).toBe(2000);
    act(() => void go("/library", { replace: true }));
    expect(place()).toBe(2000);
    act(() => void go("/library#top"));
    expect(place()).toBe(2000);
  });
});
