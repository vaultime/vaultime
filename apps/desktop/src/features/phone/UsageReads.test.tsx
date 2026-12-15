// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { act, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { syncPaired } from "@/features/settings/paired-sync";
import { MINUTE_MS, USAGE_JOIN_GAP_MS, USAGE_LATER_READ_SLACK_MS, USAGE_READ_WAIT_MS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import { usageReadsSettled } from "./usage-read";
import { noteUsage, useUsageStatus } from "./usage-status";
import { UsageReads } from "./UsageReads";

vi.mock("@/lib/tauri", () => ({ readUsage: vi.fn(), usageAccess: vi.fn() }));
vi.mock("@/lib/platform", () => ({ CAN: { pairDevices: true }, PAINTS_HIDDEN: false, warn: vi.fn(() => Promise.resolve()) }));
vi.mock("@/features/settings/paired-sync", () => ({ syncPaired: vi.fn(() => Promise.resolve()) }));

const readUsage = vi.mocked(api.readUsage);
const usageAccess = vi.mocked(api.usageAccess);
type Read = Awaited<ReturnType<typeof api.readUsage>>;

/** A promise and what settles it. */
function deferred<T>() {
  let resolve!: (value: T) => void;
  const promise = new Promise<T>((settle) => {
    resolve = settle;
  });
  return { promise, resolve };
}

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

function Status() {
  const { access, countedUntilMs, waiting } = useUsageStatus();
  return (
    <>
      <output aria-label="Status">{`${access} ${countedUntilMs}`}</output>
      <output aria-label="Waiting">{waiting.length}</output>
    </>
  );
}

function show(refresh: () => Promise<void>) {
  const library = { refresh } as unknown as ContextType<typeof LibraryContext>;
  render(
    <LibraryContext.Provider value={library}>
      <UsageReads />
      <Status />
    </LibraryContext.Provider>,
  );
}

describe("reads of the usage history", () => {
  afterEach(() => {
    vi.clearAllMocks();
    vi.useRealTimers();
    setVisibility("visible");
    noteUsage({ access: null, countedUntilMs: null, waiting: [] });
  });

  it("read each time Vaultime returns", async () => {
    // The library loads again to show what the read wrote.
    const refresh = vi.fn(() => Promise.resolve());
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({ sessions: 0, read_until_ms: 1, waiting: [] });
    show(refresh);
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    expect(refresh).not.toHaveBeenCalled();

    readUsage.mockResolvedValue({ sessions: 1, read_until_ms: 2, waiting: [] });
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledTimes(1));
    expect(readUsage).toHaveBeenCalledTimes(2);
    expect(screen.getByLabelText("Status").textContent).toBe("true 2");
  });

  it("sync paired devices at once", async () => {
    // Only a read that wrote sessions starts the sync.
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({ sessions: 0, read_until_ms: 1, waiting: [] });
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    expect(syncPaired).not.toHaveBeenCalled();

    readUsage.mockResolvedValue({ sessions: 2, read_until_ms: 2, waiting: [] });
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await vi.waitFor(() => expect(syncPaired).toHaveBeenCalledOnce());
  });

  it("note lack of access", async () => {
    // The status keeps how far play counted before.
    usageAccess.mockResolvedValue(false);
    readUsage.mockResolvedValue({ sessions: 0, read_until_ms: 5, waiting: [] });
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(screen.getByLabelText("Status").textContent).toBe("false 5"));
  });

  it("read again after held gap", async () => {
    // Vaultime stays in front while the gap of play held back runs out.
    vi.useFakeTimers();
    const refresh = vi.fn(() => Promise.resolve());
    const until_ms = Date.now() - MINUTE_MS;
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({
      sessions: 0,
      read_until_ms: until_ms - 5 * MINUTE_MS,
      waiting: [{ game_id: "tetris", from_ms: until_ms - 5 * MINUTE_MS, until_ms, in_front_ms: 5 * MINUTE_MS }],
    });
    show(refresh);
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));

    readUsage.mockResolvedValue({ sessions: 1, read_until_ms: Date.now(), waiting: [] });
    await act(() => vi.advanceTimersByTimeAsync(USAGE_JOIN_GAP_MS - MINUTE_MS));
    expect(readUsage).toHaveBeenCalledTimes(1);
    await act(() => vi.advanceTimersByTimeAsync(USAGE_LATER_READ_SLACK_MS));
    expect(readUsage).toHaveBeenCalledTimes(2);
    expect(refresh).toHaveBeenCalledOnce();

    // With nothing held back, no more reads come until Vaultime comes to the front again.
    await act(() => vi.advanceTimersByTimeAsync(2 * USAGE_JOIN_GAP_MS));
    expect(readUsage).toHaveBeenCalledTimes(2);
  });

  it("read after earliest gap ends", async () => {
    // Of two games held back, the one that stopped first decides.
    vi.useFakeTimers();
    const now = Date.now();
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({
      sessions: 0,
      read_until_ms: now - 10 * MINUTE_MS,
      waiting: [
        { game_id: "tetris", from_ms: now - 10 * MINUTE_MS, until_ms: now - 5 * MINUTE_MS, in_front_ms: 5 * MINUTE_MS },
        { game_id: "chess", from_ms: now - 4 * MINUTE_MS, until_ms: now, in_front_ms: 4 * MINUTE_MS },
      ],
    });
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    await act(() => vi.advanceTimersByTimeAsync(USAGE_JOIN_GAP_MS - 5 * MINUTE_MS + USAGE_LATER_READ_SLACK_MS));
    expect(readUsage).toHaveBeenCalledTimes(2);
  });

  it("keep reads that end hidden", async () => {
    // Vaultime went behind other apps while the read ran.
    const read = deferred<Read>();
    usageAccess.mockResolvedValue(true);
    readUsage.mockReturnValue(read.promise);
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    act(() => setVisibility("hidden"));
    await act(async () => read.resolve({ sessions: 1, read_until_ms: 7, waiting: [] }));
    await vi.waitFor(() => expect(screen.getByLabelText("Status").textContent).toBe("true 7"));
    expect(syncPaired).toHaveBeenCalledOnce();
  });

  it("cap wait on hung read", async () => {
    // A cloud check waits only so long for a read that hangs.
    const hung = deferred<Read>();
    usageAccess.mockResolvedValue(true);
    readUsage.mockReturnValueOnce(hung.promise);
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    vi.useFakeTimers();
    let settled = false;
    void usageReadsSettled().then(() => {
      settled = true;
    });
    await act(async () => {
      vi.advanceTimersByTime(USAGE_READ_WAIT_MS - 1);
    });
    expect(settled).toBe(false);
    await act(async () => {
      vi.advanceTimersByTime(1);
    });
    expect(settled).toBe(true);
    vi.useRealTimers();
    // The read ends after all, so the next test starts without one.
    await act(async () => hung.resolve({ sessions: 0, read_until_ms: 1, waiting: [] }));
    await usageReadsSettled();
  });

  it("run reads one after another", async () => {
    // A read asked for meanwhile runs after the one running.
    const first = deferred<Read>();
    usageAccess.mockResolvedValue(true);
    readUsage.mockReturnValueOnce(first.promise).mockResolvedValue({ sessions: 0, read_until_ms: 9, waiting: [] });
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await act(async () => {});
    expect(readUsage).toHaveBeenCalledTimes(1);

    await act(async () => first.resolve({ sessions: 0, read_until_ms: 8, waiting: [] }));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(2));
    await vi.waitFor(() => expect(screen.getByLabelText("Status").textContent).toBe("true 9"));
  });

  it("clear held play after reload", async () => {
    // The play a read wrote shows before the play it held back leaves.
    const loaded = deferred<void>();
    const refresh = vi.fn(() => loaded.promise);
    const until_ms = Date.now();
    noteUsage({ waiting: [{ game_id: "tetris", from_ms: until_ms - MINUTE_MS, until_ms, in_front_ms: MINUTE_MS }] });
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({ sessions: 1, read_until_ms: 3, waiting: [] });
    show(refresh);
    await vi.waitFor(() => expect(refresh).toHaveBeenCalledOnce());
    expect(screen.getByLabelText("Waiting").textContent).toBe("1");
    await act(async () => loaded.resolve());
    await vi.waitFor(() => expect(screen.getByLabelText("Waiting").textContent).toBe("0"));
  });

  it("skip later reads while away", async () => {
    // The next time Vaultime comes to the front reads again.
    vi.useFakeTimers();
    const until_ms = Date.now();
    usageAccess.mockResolvedValue(true);
    readUsage.mockResolvedValue({
      sessions: 0,
      read_until_ms: until_ms,
      waiting: [{ game_id: "tetris", from_ms: until_ms - MINUTE_MS, until_ms, in_front_ms: MINUTE_MS }],
    });
    show(vi.fn(() => Promise.resolve()));
    await vi.waitFor(() => expect(readUsage).toHaveBeenCalledTimes(1));
    act(() => setVisibility("hidden"));
    await act(() => vi.advanceTimersByTimeAsync(2 * USAGE_JOIN_GAP_MS));
    expect(readUsage).toHaveBeenCalledTimes(1);
  });
});
