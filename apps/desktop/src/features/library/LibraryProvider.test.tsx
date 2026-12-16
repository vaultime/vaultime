// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ReactNode } from "react";
import { act, render, screen } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SettingsContext } from "@/features/settings/settings-context";
import { ACTIVE_POLL_MS, LIBRARY_CHANGED_EVENT, LIVE_TOTALS_REFRESH_MS } from "@/lib/constants";
import { listGameLinks, listGames, listSessions, listStatusChanges } from "@/lib/tauri";
import type { Game, GameStatusChange, GameTotals, Session, SessionList } from "@/lib/types";
import { useLibrary, type GameSummary } from "./library-context";
import { LibraryProvider } from "./LibraryProvider";
import { fakeSettings } from "@/test/settings";

/** The revision of the library the core reports. */
let revision = 1;
/** The sessions a list without the chain checks leaves unchecked. */
let unchecked: string[] = [];
/** The sessions running now. */
let running: Session[] = [];
const events = new Map<string, () => void>();

async function listed(_days: number, checked: boolean) {
  return { sessions: [] as Session[], games: [], launchers: [], unchecked: checked ? [] : unchecked, copies: {}, unshown_copies: [], own_copies: {}, corrects: {}, before: {}, milestones: {} };
}

vi.mock("@tauri-apps/api/event", () => ({
  listen: vi.fn(async (name: string, handler: () => void) => {
    events.set(name, handler);
    return () => events.delete(name);
  }),
}));
vi.mock("@/lib/tauri", () => ({
  getActiveSessions: vi.fn(async () => ({ sessions: running, played_today_ms: 0, counted_at_ms: {}, revision })),
  getLibraryRevision: vi.fn(async () => revision),
  listGames: vi.fn(async () => []),
  listSessions: vi.fn(listed),
  listPreferredGameAssets: vi.fn(async () => []),
  listEarlierPlaytime: vi.fn(async () => []),
  listStatusChanges: vi.fn(async () => []),
  listSessionNotes: vi.fn(async () => []),
  listDevices: vi.fn(async () => []),
  listSharedPlay: vi.fn(async () => []),
  listGameLinks: vi.fn(async () => []),
  getDeviceId: vi.fn(async () => "this-pc"),
  setGameStatus: vi.fn(async () => {}),
}));

function start(page: ReactNode = <span />) {
  render(
    <SettingsContext.Provider value={fakeSettings()}>
      <LibraryProvider>{page}</LibraryProvider>
    </SettingsContext.Provider>,
  );
}

/** Lets the timers and the core's answers run. */
async function wait(ms = 0) {
  await act(async () => {
    await vi.advanceTimersByTimeAsync(ms);
  });
}

function setVisibility(state: "visible" | "hidden") {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  act(() => {
    document.dispatchEvent(new Event("visibilitychange"));
  });
}

describe("the library", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.setSystemTime(new Date(2026, 10, 17, 21, 0));
    revision = 1;
    unchecked = [];
    running = [];
    vi.mocked(listGames).mockClear();
    vi.mocked(listSessions).mockClear();
  });
  afterEach(() => {
    setVisibility("visible");
    vi.useRealTimers();
    vi.mocked(listGames).mockImplementation(async () => []);
    vi.mocked(listGameLinks).mockImplementation(async () => []);
    vi.mocked(listSessions).mockImplementation(listed);
  });

  it("reloads only on core change", async () => {
    start();
    await wait();
    expect(listGames).toHaveBeenCalledTimes(1);

    await wait(ACTIVE_POLL_MS * 3);
    expect(listGames).toHaveBeenCalledTimes(1);

    revision = 2;
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);

    // A window shown again with nothing changed shows what it had.
    setVisibility("hidden");
    await wait(ACTIVE_POLL_MS * 2);
    setVisibility("visible");
    await wait();
    expect(listGames).toHaveBeenCalledTimes(2);
  });

  it("reloads at the next mark", async () => {
    // At the load the running game still needed a minute for its next hour mark.
    const evening = { id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local", counted_runtime_ms: 600_000 } as Session;
    const marks = { hades: { reached: [], next: { hours: 10, from_hours: 0, left_ms: 60_000 } } };
    vi.mocked(listSessions).mockImplementation(async (days, checked) => ({ ...(await listed(days, checked)), sessions: [evening], milestones: marks }));
    running = [evening];
    start();
    await wait();
    const loads = vi.mocked(listGames).mock.calls.length;
    running = [{ ...evening, counted_runtime_ms: 630_000 }];
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(loads);
    running = [{ ...evening, counted_runtime_ms: 660_000 }];
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(loads + 1);
  });

  it("reads the time while playing", async () => {
    running = [{ id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local" } as Session];
    start();
    await wait();
    const games = vi.mocked(listGames).mock.calls.length;
    const checked = () => vi.mocked(listSessions).mock.calls.filter(([, withChecks]) => withChecks).length;
    await wait(LIVE_TOTALS_REFRESH_MS - ACTIVE_POLL_MS);
    expect(checked()).toBe(0);
    await wait(ACTIVE_POLL_MS);
    // The time and the marks only, the rest of the library stays.
    expect(checked()).toBe(1);
    expect(listGames).toHaveBeenCalledTimes(games);

    // A read that hangs gets none on top of it.
    vi.mocked(listSessions).mockImplementation(() => new Promise(() => {}));
    await wait(LIVE_TOTALS_REFRESH_MS * 3);
    expect(checked()).toBe(2);
  });

  it("stops reading once the game ends", async () => {
    running = [{ id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local" } as Session];
    start();
    await wait(LIVE_TOTALS_REFRESH_MS);
    const checked = () => vi.mocked(listSessions).mock.calls.filter(([, withChecks]) => withChecks).length;
    expect(checked()).toBe(1);
    running = [];
    await wait(LIVE_TOTALS_REFRESH_MS * 3);
    expect(checked()).toBe(1);
  });

  it("drops a read a reload overtook", async () => {
    vi.mocked(listGames).mockImplementation(async () => [{ id: "hades", title: "Hades" } as Game]);
    running = [{ id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local" } as Session];
    let loadedMs = 1;
    let finish: (list: SessionList) => void = () => {};
    vi.mocked(listSessions).mockImplementation(async (days, checked) => {
      const list = await listed(days, checked);
      if (checked) return new Promise<SessionList>((resolve) => (finish = resolve));
      return { ...list, games: [{ game_id: "hades", runtime_ms: loadedMs } as GameTotals] };
    });
    function Time() {
      const { summaries } = useLibrary();
      return <output>{summaries.map((summary) => `${summary.runtimeMs}ms`).join(",")}</output>;
    }
    start(<Time />);
    await wait(LIVE_TOTALS_REFRESH_MS);
    // A session ends while the read of the running game's time is under way.
    loadedMs = 3;
    revision = 2;
    await wait(ACTIVE_POLL_MS);
    expect(screen.getByText("3ms")).toBeTruthy();
    const late = { ...(await listed(7, true)), games: [{ game_id: "hades", runtime_ms: 2 } as GameTotals] };
    await act(async () => finish(late));
    await wait();
    expect(screen.getByText("3ms")).toBeTruthy();
  });

  it("keeps summaries a read leaves", async () => {
    // A minute read moves the running game's time alone, so only its summary is new.
    vi.mocked(listGames).mockImplementation(async () => [
      { id: "hades", title: "Hades", metadata_json: "{}" } as Game,
      { id: "celeste", title: "Celeste", metadata_json: "{}" } as Game,
    ]);
    running = [{ id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local" } as Session];
    let runtimeMs = 1;
    vi.mocked(listSessions).mockImplementation(async (days, checked) => ({
      ...(await listed(days, checked)),
      games: [
        { game_id: "hades", runtime_ms: runtimeMs } as GameTotals,
        { game_id: "celeste", runtime_ms: 7 } as GameTotals,
      ],
    }));
    let library!: ReturnType<typeof useLibrary>;
    function Grab() {
      library = useLibrary();
      return null;
    }
    start(<Grab />);
    await wait();
    const before = library;
    runtimeMs = 2;
    await wait(LIVE_TOTALS_REFRESH_MS);
    const byId = (summaries: GameSummary[], id: string) => summaries.find((summary) => summary.game.id === id);
    expect(byId(library.summaries, "hades")?.runtimeMs).toBe(2);
    expect(byId(library.summaries, "hades")).not.toBe(byId(before.summaries, "hades"));
    expect(byId(library.summaries, "hades")?.tint).toBe(byId(before.summaries, "hades")?.tint);
    expect(byId(library.summaries, "celeste")).toBe(byId(before.summaries, "celeste"));
    // Titles, covers and tints stayed, so pages that show only those keep their memos.
    expect(library.looks).toBe(before.looks);
  });

  it("reads nothing while hidden", async () => {
    running = [{ id: "evening", game_id: "hades", ended_at_wall: null, integrity_status: "local" } as Session];
    start();
    await wait();
    const reads = vi.mocked(listSessions).mock.calls.length;
    setVisibility("hidden");
    await wait(LIVE_TOTALS_REFRESH_MS * 3);
    expect(listSessions).toHaveBeenCalledTimes(reads);
  });

  it("reloads when a session ends", async () => {
    // Also before the revision the core read shows the end.
    start();
    await wait();
    running = [{ id: "evening", integrity_status: "local" } as Session];
    revision = 2;
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);

    // The session ended between the core's look at the revision and its list
    // of running sessions.
    running = [];
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(3);
  });

  it("skips an event already polled", async () => {
    start();
    await wait();
    revision = 2;
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);

    // As when a game starts: the poll saw it, then the tray's event comes.
    await act(async () => events.get(LIBRARY_CHANGED_EVENT)?.());
    await wait();
    expect(listGames).toHaveBeenCalledTimes(2);

    revision = 3;
    await act(async () => events.get(LIBRARY_CHANGED_EVENT)?.());
    await wait();
    expect(listGames).toHaveBeenCalledTimes(3);
  });

  it("checks hidden loads once shown", async () => {
    // A load while the window was hidden left its chains unchecked.
    unchecked = ["session"];
    const checks = () => vi.mocked(listSessions).mock.calls.filter(([, checked]) => checked).length;
    start();
    await wait();
    expect(checks()).toBe(1);

    // A game ends while the window waits in the tray.
    setVisibility("hidden");
    revision = 2;
    await act(async () => events.get(LIBRARY_CHANGED_EVENT)?.());
    await wait();
    expect(listGames).toHaveBeenCalledTimes(2);
    expect(checks()).toBe(1);

    setVisibility("visible");
    await wait();
    expect(checks()).toBe(2);
  });

  it("counts game checking until checked", async () => {
    vi.mocked(listGames).mockImplementation(async () => [
      { id: "main", title: "Main" } as Game,
      { id: "other", title: "Other" } as Game,
    ]);
    let release = () => {};
    const checks = new Promise<void>((resolve) => {
      release = resolve;
    });
    vi.mocked(listSessions).mockImplementation(async (_days, checked) => {
      if (checked) await checks;
      return {
        // A session of a linked install, shown as the game it counts as.
        sessions: [{ id: "evening", game_id: "main", recorded_game_id: "copy" } as Session],
        games: [],
        launchers: [],
        unchecked: checked ? [] : ["evening"],
        copies: {},
        unshown_copies: [],
        own_copies: {},
        corrects: {},
        before: {},
        milestones: {},
      };
    });
    function Checking() {
      const { summaries } = useLibrary();
      return <output>{summaries.map((summary) => `${summary.game.id} ${summary.checking}`).join(",")}</output>;
    }
    start(<Checking />);
    await wait();
    expect(screen.getByText("main true,other false")).toBeTruthy();

    release();
    await wait();
    expect(screen.getByText("main false,other false")).toBeTruthy();
  });

  it("checks again after failed check", async () => {
    // The sessions read, but their chain check failed, so their trust labels still wait for it.
    unchecked = ["session"];
    const checks = () => vi.mocked(listSessions).mock.calls.filter(([, checked]) => checked).length;
    vi.mocked(listSessions).mockImplementationOnce(listed).mockRejectedValueOnce(new Error("busy"));
    start();
    await wait();
    expect(checks()).toBe(1);
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);
    expect(checks()).toBe(2);
    // Checked, it waits for the next change.
    await wait(ACTIVE_POLL_MS * 2);
    expect(listGames).toHaveBeenCalledTimes(2);
  });

  it("keeps the newest status list", async () => {
    vi.mocked(listGames).mockImplementation(async () => [{ id: "hades", title: "Hades" } as Game]);
    let library!: ReturnType<typeof useLibrary>;
    function Status() {
      library = useLibrary();
      return <output>{library.summaries.map((summary) => summary.status ?? "none").join(",")}</output>;
    }
    start(<Status />);
    await wait();
    const answers: ((changes: GameStatusChange[]) => void)[] = [];
    vi.mocked(listStatusChanges).mockImplementation(() => new Promise((resolve) => answers.push(resolve)));
    const change = (status: GameStatusChange["status"]): GameStatusChange => ({
      id: status,
      game_id: "hades",
      status,
      changed_at: "2026-11-17T20:00:00Z",
    });
    try {
      act(() => {
        void library.setStatus("hades", "playing");
        void library.setStatus("hades", "finished");
      });
      await wait();
      expect(answers).toHaveLength(2);
      // The list read after the second change answers first, the one of the first change last.
      await act(async () => answers[1]([change("playing"), change("finished")]));
      await act(async () => answers[0]([change("playing")]));
      await wait();
      expect(screen.getByText("finished")).toBeTruthy();
    } finally {
      vi.mocked(listStatusChanges).mockImplementation(async () => []);
    }
  });

  it("overtaken load ends with newer", async () => {
    // An older load waits until the newer one that overtook it showed.
    let library!: ReturnType<typeof useLibrary>;
    function Grab() {
      library = useLibrary();
      return null;
    }
    start(<Grab />);
    await wait();
    const settles = () => {
      let settle!: (games: Game[]) => void;
      const promise = new Promise<Game[]>((resolve) => (settle = resolve));
      return { promise, settle };
    };
    const older = settles();
    const newer = settles();
    vi.mocked(listGames).mockReturnValueOnce(older.promise).mockReturnValueOnce(newer.promise);
    let ended = false;
    act(() => {
      void library.refresh().then(() => {
        ended = true;
      });
      void library.refresh();
    });
    await act(async () => older.settle([]));
    await wait();
    expect(ended).toBe(false);
    await act(async () => newer.settle([]));
    await wait();
    expect(ended).toBe(true);
  });

  it("retries failed load next poll", async () => {
    start();
    await wait();
    vi.mocked(listGames).mockRejectedValueOnce(new Error("busy"));
    revision = 2;
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(3);
  });

  it("reloads when a day begins", async () => {
    // The counts of recent play move with the day.
    start();
    await wait();
    vi.setSystemTime(new Date(2026, 10, 18, 0, 0, 30));
    await wait(ACTIVE_POLL_MS);
    expect(listGames).toHaveBeenCalledTimes(2);
  });
});
