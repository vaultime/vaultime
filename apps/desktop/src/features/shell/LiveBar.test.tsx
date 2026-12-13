// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, cleanup, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AwayTimerContext } from "@/features/away/away-timer-context";
import { ActiveContext, CountedAtContext, LibraryContext } from "@/features/library/library-context";
import { noteUsage } from "@/features/phone/usage-status";
import { MAX_TICK_GAP_MS, MINUTE_MS, SECOND_MS, USAGE_JOIN_GAP_MS } from "@/lib/constants";
import { formatClock, formatClockTime } from "@/lib/time";
import type { AwayTimer, Game, GameLink, Session, WaitingPlay } from "@/lib/types";
import { ENVIRONMENT_EVENT } from "@/lib/page-environment";
import { at, session } from "@/test/sessions";
import { CompactTimerBar, LiveBar } from "./LiveBar";

const can = vi.hoisted(() => ({ trackLive: true }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), CAN: can }));

const NOW = new Date(2026, 10, 17, 21, 0);

const games = [
  { id: "launcher", title: "Launcher", executable_path: "C:/launcher.exe", metadata_json: '{"steps_aside":true}' },
  { id: "hades", title: "Hades", executable_path: "C:/hades.exe", metadata_json: "{}" },
  { id: "tetris", title: "Tetris", executable_path: null, metadata_json: "{}" },
  { id: "secret", title: "Secret Garden", executable_path: "C:/secret.exe", metadata_json: "{}", is_hidden: true },
] as Game[];

/** Hades, running for ten minutes as of the tracker's last count. */
const hades = session(at(2026, 11, 17, 20, 50), 10, { id: "hades-now", game_id: "hades", ended_at_wall: null });
/** The launcher Hades started from, whose clock stands still while Hades runs. */
const launcher = session(at(2026, 11, 17, 19, 0), 110, { id: "launcher-now", game_id: "launcher", ended_at_wall: null });

function show({
  active = [],
  countedAt = {},
  timer = null,
  compact = false,
  stop = () => {},
  links = [],
}: {
  active?: Session[];
  countedAt?: Record<string, number>;
  timer?: AwayTimer | null;
  compact?: boolean;
  stop?: () => void;
  links?: Partial<GameLink>[];
}) {
  const library = {
    games,
    covers: { secret: "art://secret" },
    summaries: [{ game: games[3], tint: { fill: "rgb(200 0 0)" } }],
    idleThresholdSeconds: 300,
    thisDeviceId: "desktop",
    links,
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  render(
    <MemoryRouter>
      <LibraryContext.Provider value={library}>
        <AwayTimerContext.Provider value={{ timer, start: async () => {}, stop }}>
          <ActiveContext.Provider value={active}>
            <CountedAtContext.Provider value={countedAt}>
              {compact ? <CompactTimerBar /> : <LiveBar />}
            </CountedAtContext.Provider>
          </ActiveContext.Provider>
        </AwayTimerContext.Provider>
      </LibraryContext.Provider>
    </MemoryRouter>,
  );
}

/** Moves the clock on, with the ticks that fall in between. */
function wait(ms: number) {
  act(() => {
    vi.advanceTimersByTime(ms);
  });
}

function clocks(): string[] {
  return screen.getAllByRole("timer").map((clock) => clock.textContent ?? "");
}

describe("the live bar", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(NOW);
  });

  afterEach(() => {
    vi.useRealTimers();
  });

  it("runs clock from last count", () => {
    // The clock goes on from when the tracker last counted the session.
    show({
      active: [launcher, hades],
      countedAt: { [launcher.id]: NOW.getTime() - 50 * SECOND_MS, [hades.id]: NOW.getTime() - 20 * SECOND_MS },
    });
    expect(screen.getByText("Hades")).toBeTruthy();
    expect(clocks()).toEqual(["00:10:20"]);
    wait(5 * SECOND_MS);
    expect(clocks()).toEqual(["00:10:25"]);
  });

  it("keeps trust label whole", () => {
    // The start time shows whole or wraps out of sight.
    show({ active: [{ ...hades, integrity_status: "suspicious" }], countedAt: { [hades.id]: NOW.getTime() } });
    const trust = screen.getByText("Suspicious");
    const since = screen.getByText("Since 20:50");
    // The layout checks fail for either one shortened.
    for (const part of [trust, since]) {
      expect(part.hasAttribute("data-layout-whole")).toBe(true);
      expect(part.className).not.toContain("truncate");
    }
    // The label comes first and the time wraps away, onto a line the box hides.
    const line = trust.parentElement!;
    expect(since.parentElement).toBe(line);
    expect(trust.className).toContain("order-first");
    expect(line.className).toContain("flex-wrap");
    expect(line.className).toContain("overflow-hidden");
    expect(line.className).toContain("h-lh");
  });

  it("stops MAX_TICK_GAP_MS past count", () => {
    show({ active: [hades], countedAt: { [hades.id]: NOW.getTime() } });
    wait(MAX_TICK_GAP_MS - SECOND_MS);
    expect(clocks()).toEqual([formatClock(hades.counted_runtime_ms + MAX_TICK_GAP_MS - SECOND_MS)]);
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual([formatClock(hades.counted_runtime_ms + MAX_TICK_GAP_MS)]);
  });

  it("runs away timer without cap", () => {
    // The timer is for play away from this PC.
    show({ timer: { game_id: "hades", started_at: new Date(NOW.getTime() - 95.5 * MINUTE_MS).toISOString(), length_known: true } });
    expect(screen.getByText("Away from this PC").parentElement!.textContent).toBe("Away from this PC\u00a0since 19:24");
    expect(clocks()).toEqual(["01:35:30"]);
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual(["01:45:30"]);
  });

  it("away timer outlives stopped clock", () => {
    // The clock of the session beside it stopped at its cap.
    show({
      active: [hades],
      countedAt: { [hades.id]: NOW.getTime() },
      timer: { game_id: "launcher", started_at: NOW.toISOString(), length_known: true },
    });
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual([formatClock(hades.counted_runtime_ms + MAX_TICK_GAP_MS), "00:10:00"]);
  });
});

describe("the live bar of a build that sees no game run", () => {
  afterEach(() => {
    can.trackLive = true;
    noteUsage({ waiting: [] });
  });

  /** Play of `game_id` a read held back, in front for `minutes` up to `untilMinutesAgo` before now. */
  function waiting(game_id: string, minutes: number, untilMinutesAgo = 1): WaitingPlay {
    const until_ms = Date.now() - untilMinutesAgo * MINUTE_MS;
    return { game_id, from_ms: until_ms - minutes * MINUTE_MS, until_ms, in_front_ms: minutes * MINUTE_MS };
  }

  it("shows held play like a game", () => {
    can.trackLive = false;
    noteUsage({ waiting: [waiting("hades", 5)] });
    show({});
    const played = screen.getByText(/^Just played/).parentElement!;
    const journal = screen.getByText(/^session open till/);
    expect(screen.getByText("Hades")).toBeTruthy();
    // The time the session holds, never more on top of it.
    expect(played.textContent).toBe("Just played 5m,");
    // Open until the gap passes, which the session line in the journal explains.
    const until = formatClockTime(new Date(Date.now() - MINUTE_MS + USAGE_JOIN_GAP_MS));
    expect(journal.textContent).toBe(`session open till ${until}`);
    expect(screen.getByRole("link", { name: "Open Hades" }).getAttribute("href")).toBe("/library/hades");
    // The parts wrap onto lines of their own where they do not fit side by side, the time and the play whole.
    expect(played.hasAttribute("data-layout-whole")).toBe(true);
    expect(screen.getByText(until).hasAttribute("data-layout-whole")).toBe(true);
    expect(journal.parentElement!.className).toContain("flex-wrap");
  });

  it("shows latest held game", () => {
    // It names how many others wait and shows play under a minute as <1m.
    can.trackLive = false;
    noteUsage({ waiting: [waiting("tetris", 0.5, 0), waiting("hades", 20, 4)] });
    show({});
    const bar = screen.getByRole("contentinfo", { name: "Live session" });
    expect(bar.textContent).toContain("Tetrisand 1 more");
    expect(bar.textContent).toContain("<1m");
  });

  it("shows phone game by link", () => {
    // A linked phone game shows as the game it counts as.
    can.trackLive = false;
    noteUsage({ waiting: [waiting("hades-phone", 5)] });
    show({ links: [{ game_id: "hades-phone", linked_game_id: "hades" }] });
    expect(screen.getByRole("link", { name: "Open Hades" })).toBeTruthy();
  });

  it("shows held play over tabs", () => {
    // Only in a compact window and while no timer runs.
    can.trackLive = false;
    noteUsage({ waiting: [waiting("hades", 65)] });
    show({ compact: true });
    expect(screen.getByText("Hades")).toBeTruthy();
    expect(screen.getByText(/^Just played/).textContent).toBe("Just played 1h 05m,");
    cleanup();
    show({ compact: true, timer: { game_id: "tetris", started_at: new Date().toISOString(), length_known: true } });
    expect(screen.getByText("Tetris")).toBeTruthy();
    expect(screen.queryByText(/Just played/)).toBeNull();
  });

  it("leaves low windows to page", () => {
    // A window as low as a phone held across keeps its room for the page.
    can.trackLive = false;
    noteUsage({ waiting: [waiting("hades", 5)] });
    document.documentElement.style.setProperty("--window-width", "800px");
    document.documentElement.style.setProperty("--window-height", "360px");
    act(() => {
      window.dispatchEvent(new Event(ENVIRONMENT_EVENT));
    });
    show({ compact: true });
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
    document.documentElement.style.removeProperty("--window-width");
    document.documentElement.style.removeProperty("--window-height");
  });

  it("stays away while nothing is timed", () => {
    can.trackLive = false;
    show({});
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
  });

  it("keeps away start time whole", () => {
    // The start time shows whole or wraps out of sight.
    can.trackLive = false;
    show({ timer: { game_id: "hades", started_at: new Date().toISOString(), length_known: true } });
    const away = screen.getByText(/^Away from this/);
    const since = screen.getByText(/^since \d/);
    expect(since.hasAttribute("data-layout-whole")).toBe(true);
    expect(since.className).not.toContain("truncate");
    expect(since.parentElement).toBe(away.parentElement);
    expect(away.parentElement!.className).toContain("flex-wrap");
    expect(away.parentElement!.className).toContain("overflow-hidden");
  });

  it("shows timer over compact tabs", () => {
    // Its Stop button ends the timer.
    can.trackLive = false;
    const stop = vi.fn();
    show({ compact: true, stop, timer: { game_id: "hades", started_at: new Date().toISOString(), length_known: true } });
    expect(screen.getByText("Hades")).toBeTruthy();
    expect(screen.getByRole("timer")).toBeTruthy();
    act(() => screen.getByRole("button", { name: "Stop" }).click());
    expect(stop).toHaveBeenCalledOnce();
  });

  it("names Stop by its game", () => {
    show({
      active: [hades],
      countedAt: { [hades.id]: NOW.getTime() },
      timer: { game_id: "tetris", started_at: new Date().toISOString(), length_known: true },
    });
    expect(screen.getByRole("button", { name: "Stop the timer for Tetris" })).toBeTruthy();
  });

  it("hides a hidden game's name", () => {
    const secret = { ...hades, id: "secret-now", game_id: "secret" };
    show({ active: [secret], countedAt: { [secret.id]: NOW.getTime() } });
    const bar = screen.getByRole("contentinfo", { name: "Live session" });
    expect(screen.getByText("A hidden game")).toBeTruthy();
    expect(bar.textContent).not.toContain("Secret");
    expect(bar.querySelector("img")).toBeNull();
    expect(bar.getAttribute("style")).toBeNull();
    expect(screen.getByRole("link", { name: "Open a hidden game" })).toBeTruthy();
  });

  it("hides a hidden game's timer", () => {
    can.trackLive = false;
    show({ compact: true, timer: { game_id: "secret", started_at: new Date().toISOString(), length_known: true } });
    expect(screen.getByText("A hidden game")).toBeTruthy();
    expect(screen.queryByText(/Secret/)).toBeNull();
  });

  it("leaves idle compact window alone", () => {
    show({ compact: true });
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
  });

  it("gives room to the keyboard", () => {
    can.trackLive = false;
    document.documentElement.style.setProperty("--keyboard", "300px");
    act(() => {
      window.dispatchEvent(new Event(ENVIRONMENT_EVENT));
    });
    show({ timer: { game_id: "hades", started_at: new Date().toISOString(), length_known: true } });
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
    document.documentElement.style.removeProperty("--keyboard");
  });
});
