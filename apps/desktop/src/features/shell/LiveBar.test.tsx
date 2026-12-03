// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { AwayTimerContext } from "@/features/away/away-timer-context";
import { ActiveContext, CountedAtContext, LibraryContext } from "@/features/library/library-context";
import { MAX_TICK_GAP_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import { formatClock } from "@/lib/time";
import type { AwayTimer, Game, Session } from "@/lib/types";
import { ENVIRONMENT_EVENT } from "@/lib/page-environment";
import { at, session } from "@/test/sessions";
import { CompactTimerBar, LiveBar } from "./LiveBar";

const can = vi.hoisted(() => ({ trackLive: true }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), CAN: can }));

const NOW = new Date(2026, 10, 17, 21, 0);

const games = [
  { id: "launcher", title: "Launcher", executable_path: "C:/launcher.exe", metadata_json: '{"steps_aside":true}' },
  { id: "hades", title: "Hades", executable_path: "C:/hades.exe", metadata_json: "{}" },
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
}: {
  active?: Session[];
  countedAt?: Record<string, number>;
  timer?: AwayTimer | null;
  compact?: boolean;
  stop?: () => void;
}) {
  const library = {
    games,
    covers: {},
    summaries: [],
    idleThresholdSeconds: 300,
    thisDeviceId: "desktop",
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

  it("runs the clock on from when the tracker counted the session being played", () => {
    show({
      active: [launcher, hades],
      countedAt: { [launcher.id]: NOW.getTime() - 50 * SECOND_MS, [hades.id]: NOW.getTime() - 20 * SECOND_MS },
    });
    expect(screen.getByText("Hades")).toBeTruthy();
    expect(clocks()).toEqual(["00:10:20"]);
    wait(5 * SECOND_MS);
    expect(clocks()).toEqual(["00:10:25"]);
  });

  it("keeps the trust label whole, and the start time whole or out of sight", () => {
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

  it("stops at most MAX_TICK_GAP_MS past the last count", () => {
    show({ active: [hades], countedAt: { [hades.id]: NOW.getTime() } });
    wait(MAX_TICK_GAP_MS - SECOND_MS);
    expect(clocks()).toEqual([formatClock(hades.runtime_ms + MAX_TICK_GAP_MS - SECOND_MS)]);
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual([formatClock(hades.runtime_ms + MAX_TICK_GAP_MS)]);
  });

  it("runs the timer for play away from this PC without a cap", () => {
    show({ timer: { game_id: "hades", started_at: new Date(NOW.getTime() - 95.5 * MINUTE_MS).toISOString() } });
    expect(screen.getByText("Away from this PC").parentElement!.textContent).toBe("Away from this PC\u00a0since 19:24");
    expect(clocks()).toEqual(["01:35:30"]);
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual(["01:45:30"]);
  });

  it("runs the away timer on beside a session whose clock stopped", () => {
    show({
      active: [hades],
      countedAt: { [hades.id]: NOW.getTime() },
      timer: { game_id: "launcher", started_at: NOW.toISOString() },
    });
    wait(10 * MINUTE_MS);
    expect(clocks()).toEqual([formatClock(hades.runtime_ms + MAX_TICK_GAP_MS), "00:10:00"]);
  });
});

describe("the live bar of a build that sees no game run", () => {
  afterEach(() => {
    can.trackLive = true;
  });

  it("stays away while nothing is timed", () => {
    can.trackLive = false;
    show({});
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
  });

  it("shows the timer for play away, with its start time whole or out of sight", () => {
    can.trackLive = false;
    show({ timer: { game_id: "hades", started_at: new Date().toISOString() } });
    const away = screen.getByText(/^Away from this/);
    const since = screen.getByText(/^since \d/);
    expect(since.hasAttribute("data-layout-whole")).toBe(true);
    expect(since.className).not.toContain("truncate");
    expect(since.parentElement).toBe(away.parentElement);
    expect(away.parentElement!.className).toContain("flex-wrap");
    expect(away.parentElement!.className).toContain("overflow-hidden");
  });

  it("shows the timer over the tabs of a compact window, with a way to stop it", () => {
    can.trackLive = false;
    const stop = vi.fn();
    show({ compact: true, stop, timer: { game_id: "hades", started_at: new Date().toISOString() } });
    expect(screen.getByText("Hades")).toBeTruthy();
    expect(screen.getByRole("timer")).toBeTruthy();
    act(() => screen.getByRole("button", { name: "Stop" }).click());
    expect(stop).toHaveBeenCalledOnce();
  });

  it("leaves a compact window alone while nothing is timed", () => {
    show({ compact: true });
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
  });

  it("gives its room to the keyboard while that is up", () => {
    can.trackLive = false;
    document.documentElement.style.setProperty("--keyboard", "300px");
    act(() => {
      window.dispatchEvent(new Event(ENVIRONMENT_EVENT));
    });
    show({ timer: { game_id: "hades", started_at: new Date().toISOString() } });
    expect(screen.queryByRole("contentinfo", { name: "Live session" })).toBeNull();
    document.documentElement.style.removeProperty("--keyboard");
  });
});
