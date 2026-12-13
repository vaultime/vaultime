// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { MINUTE_MS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import type { AwayTimer, GameLink } from "@/lib/types";
import { useAwayTimer } from "./away-timer-context";
import { AwayTimerProvider } from "./AwayTimerProvider";
import { settle, waitUntil } from "@/test/waits";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({
  getAwayTimer: vi.fn(),
  startAwayTimer: vi.fn(),
  clearAwayTimer: vi.fn(async () => {}),
  addManualSession: vi.fn(async () => ({})),
  saveAwayPlay: vi.fn(async () => ({})),
}));

const refresh = vi.fn(async () => {});

function Controls() {
  const { timer, start, stop } = useAwayTimer();
  return (
    <>
      <p>{timer ? `Timing ${timer.game_id}` : "No timer"}</p>
      <button type="button" onClick={() => void start("hades")}>
        Start
      </button>
      <button type="button" onClick={stop}>
        Stop
      </button>
    </>
  );
}

function renderWith(timer: AwayTimer | null, links: Partial<GameLink>[] = []) {
  vi.mocked(api.getAwayTimer).mockResolvedValue(timer);
  const library = {
    loaded: true,
    games: [{ id: "hades", title: "Hades", launcher_source: null }],
    summaries: [],
    links,
    thisDeviceId: "desktop",
    refresh,
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  render(
    <LibraryContext.Provider value={library}>
      <AwayTimerProvider>
        <Controls />
      </AwayTimerProvider>
    </LibraryContext.Provider>,
  );
}

/** A timer for Hades that started 95 and a half minutes ago. */
function running(): AwayTimer {
  return { game_id: "hades", started_at: new Date(Date.now() - 95.5 * MINUTE_MS).toISOString(), length_known: true };
}

describe("the timer for play away from this PC", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("starts for a game", async () => {
    vi.mocked(api.startAwayTimer).mockResolvedValue({ game_id: "hades", started_at: new Date().toISOString(), length_known: true });
    renderWith(null);
    fireEvent.click(await screen.findByRole("button", { name: "Start" }));
    expect(await screen.findByText("Timing hades")).toBeTruthy();
    expect(api.startAwayTimer).toHaveBeenCalledWith("hades");
  });

  it("saves a session on stop", async () => {
    renderWith(running());
    await screen.findByText("Timing hades");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(await screen.findByText("Save the timed play")).toBeTruthy();
    expect((screen.getByLabelText("Hours") as HTMLInputElement).value).toBe("1");
    expect((screen.getByLabelText("Minutes") as HTMLInputElement).value).toBe("35");
    fireEvent.click(screen.getByRole("button", { name: "Save session" }));
    expect(await screen.findByText("No timer")).toBeTruthy();
    // One step of the core saves the play and stops the timer.
    expect(api.saveAwayPlay).toHaveBeenCalledWith("hades", expect.any(String), 95 * MINUTE_MS, "", null);
    expect(api.clearAwayTimer).not.toHaveBeenCalled();
    expect(api.addManualSession).not.toHaveBeenCalled();
    expect(refresh).toHaveBeenCalled();
  });

  it("keeps timing when the save fails", async () => {
    vi.mocked(api.saveAwayPlay).mockRejectedValueOnce({ kind: "database", message: "the disk is full" });
    renderWith(running());
    await screen.findByText("Timing hades");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    fireEvent.click(await screen.findByRole("button", { name: "Save session" }));
    expect(await screen.findByText(/disk is full/)).toBeTruthy();
    expect(screen.getByText("Timing hades")).toBeTruthy();
    expect(api.clearAwayTimer).not.toHaveBeenCalled();
    expect(refresh).not.toHaveBeenCalled();
  });

  it("drops timer of deleted game", async () => {
    vi.mocked(api.getAwayTimer)
      .mockResolvedValueOnce({ game_id: "gone", started_at: new Date().toISOString(), length_known: true })
      .mockResolvedValue(null);
    renderWith(null);
    await waitFor(() => expect(api.getAwayTimer).toHaveBeenCalledTimes(2));
    expect(await screen.findByText("No timer")).toBeTruthy();
  });

  it("follows a link made since", async () => {
    // The game timed was linked since, so the play goes to the game it counts as.
    renderWith({ ...running(), game_id: "hades-gog" }, [
      { game_id: "hades-gog", linked_game_id: "hades", origin_device_id: null, launcher_source: "gog" },
    ]);
    await screen.findByText("Timing hades");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    fireEvent.click(await screen.findByRole("button", { name: "Save session" }));
    await waitFor(() =>
      expect(api.saveAwayPlay).toHaveBeenCalledWith("hades", expect.any(String), 95 * MINUTE_MS, "", null),
    );
    // Once as the page opens and once as the timer stops, never for the link.
    expect(api.getAwayTimer).toHaveBeenCalledTimes(2);
  });

  it("takes start from core", async () => {
    // The core reads the start anew as the timer stops.
    renderWith(running());
    await screen.findByText("Timing hades");
    // The clock was set back an hour since, which the core leaves out.
    vi.mocked(api.getAwayTimer).mockResolvedValue({
      game_id: "hades",
      started_at: new Date(Date.now() - 35.5 * MINUTE_MS).toISOString(),
      length_known: true,
    });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(await screen.findByText("Save the timed play")).toBeTruthy();
    expect((screen.getByLabelText("Hours") as HTMLInputElement).value).toBe("0");
    expect((screen.getByLabelText("Minutes") as HTMLInputElement).value).toBe("35");
  });

  it("asks length after clock change", async () => {
    // The core cannot tell how long the timer ran.
    renderWith(running());
    await screen.findByText("Timing hades");
    vi.mocked(api.getAwayTimer).mockResolvedValue({ ...running(), length_known: false });
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(await screen.findByText(/The clock changed while the timer ran/)).toBeTruthy();
    expect((screen.getByLabelText("Hours") as HTMLInputElement).value).toBe("");
    expect((screen.getByLabelText("Minutes") as HTMLInputElement).value).toBe("");
    expect((screen.getByRole("button", { name: "Save session" }) as HTMLButtonElement).disabled).toBe(true);
  });

  it("asks once about unknown timer", async () => {
    // The timer is of a game the page cannot show.
    renderWith({ game_id: "kept", started_at: new Date().toISOString(), length_known: true });
    await waitUntil(() => expect(api.getAwayTimer).toHaveBeenCalledTimes(2));
    await settle();
    expect(api.getAwayTimer).toHaveBeenCalledTimes(2);
  });

  it("discards without a session", async () => {
    renderWith(running());
    await screen.findByText("Timing hades");
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    fireEvent.click(await screen.findByRole("button", { name: "Discard" }));
    expect(await screen.findByText("No timer")).toBeTruthy();
    expect(api.clearAwayTimer).toHaveBeenCalled();
    expect(api.addManualSession).not.toHaveBeenCalled();
  });
});
