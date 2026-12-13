// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { SHOWN_CHECK_MIN_MS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import type { AddedGame, DiscoveredGame, NewGames } from "@/lib/types";
import { useFoundGames } from "./use-found-games";

vi.mock("@/lib/tauri", () => ({
  listFoundGames: vi.fn(),
  rememberOfferedGames: vi.fn(async () => 0),
}));

const TUNIC: DiscoveredGame = {
  title: "Tunic",
  executable_path: "C:/Games/Tunic/Tunic.exe",
  install_folder: "C:/Games/Tunic",
  source: "epic",
  source_id: null,
  already_added: false,
  same_game: null,
};
const HADES: AddedGame = {
  game_id: "hades",
  title: "Hades",
  executable_path: "C:/Games/Hades/Hades.exe",
  source: "epic",
  same_game: null,
  sessions: 0,
  installs_going: 0,
  linked_elsewhere: 0,
};
const BOTH: NewGames = { games: [TUNIC], unpicked: [], added: [HADES] };

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

/** The window comes in front once the last check is old enough to count. */
function comeBack() {
  vi.setSystemTime(Date.now() + SHOWN_CHECK_MIN_MS);
  window.dispatchEvent(new Event("focus"));
}

describe("useFoundGames", () => {
  beforeEach(() => {
    vi.useFakeTimers({ toFake: ["Date"] });
    vi.mocked(api.listFoundGames).mockResolvedValue(BOTH);
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.clearAllMocks();
    document.body.innerHTML = "";
    setVisibility("visible");
  });

  it("waits until the window shows", async () => {
    setVisibility("hidden");
    const { result } = renderHook(() => useFoundGames(false));
    expect(api.listFoundGames).not.toHaveBeenCalled();
    act(() => setVisibility("visible"));
    await waitFor(() => expect(result.current.found).toEqual(BOTH));
    expect(api.rememberOfferedGames).toHaveBeenCalledWith([TUNIC.executable_path, TUNIC.install_folder]);
  });

  it("never opens over a dialog", async () => {
    const dialog = document.createElement("div");
    dialog.setAttribute("role", "dialog");
    document.body.append(dialog);
    const { result, rerender } = renderHook(({ other }) => useFoundGames(other), {
      initialProps: { other: false },
    });
    expect(api.listFoundGames).not.toHaveBeenCalled();
    // Nor over one from the address, until the window comes back.
    dialog.remove();
    rerender({ other: true });
    act(() => comeBack());
    expect(api.listFoundGames).not.toHaveBeenCalled();
    rerender({ other: false });
    expect(api.listFoundGames).not.toHaveBeenCalled();
    act(() => comeBack());
    await waitFor(() => expect(result.current.found).toEqual(BOTH));
  });

  it("shows offer before added games", async () => {
    const { result } = renderHook(() => useFoundGames(false));
    await waitFor(() => expect(result.current.found).toEqual(BOTH));
    act(() => result.current.dismiss());
    expect(result.current.found).toEqual({ ...BOTH, games: [] });
    act(() => result.current.dismiss());
    expect(result.current.found).toBeNull();
  });

  it("asks again only on return", async () => {
    // Only as the window comes back, never right after a dismiss.
    vi.mocked(api.listFoundGames).mockResolvedValue({ games: [], unpicked: [], added: [HADES] });
    const { result } = renderHook(() => useFoundGames(false));
    await waitFor(() => expect(result.current.found).not.toBeNull());
    // A keep that failed leaves the games waiting in the core.
    act(() => result.current.dismiss());
    await act(async () => {});
    expect(result.current.found).toBeNull();
    expect(api.listFoundGames).toHaveBeenCalledOnce();
    act(() => comeBack());
    await waitFor(() => expect(result.current.found).not.toBeNull());
    expect(api.listFoundGames).toHaveBeenCalledTimes(2);
  });
});
