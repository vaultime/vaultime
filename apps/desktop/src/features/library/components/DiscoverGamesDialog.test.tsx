// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { warn } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { SeenGame } from "@/lib/types";
import { DiscoverGamesDialog } from "./DiscoverGamesDialog";

vi.mock("@/lib/tauri", () => ({
  listSeenGames: vi.fn(),
  importDiscoveredGames: vi.fn(async () => []),
  ignoreProgram: vi.fn(async () => {}),
  discoverSteamGames: vi.fn(async () => []),
  discoverLauncherGames: vi.fn(async () => []),
  getDefaultScanPaths: vi.fn(async () => []),
  discoverGames: vi.fn(async () => []),
  rememberOfferedGames: vi.fn(async () => 0),
}));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), warn: vi.fn(async () => {}) }));

const HINT = /shows here under Seen running once it ran in front for 10 minutes, in one run or several/;

function seen(title: string): SeenGame {
  return {
    title,
    executable_path: `C:/Games/${title}/${title}.exe`,
    install_folder: `C:/Games/${title}`,
    source: "folder_scan",
    source_id: null,
    already_added: false,
    same_game: null,
    front_seconds: 25 * 60,
  };
}

async function openWith(games: SeenGame[]) {
  vi.mocked(api.listSeenGames).mockResolvedValue(games);
  const onImported = vi.fn();
  render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={onImported} />);
  return { onImported, list: await screen.findByRole("region", { name: "Seen running" }) };
}

describe("programs seen running in Discover", () => {
  beforeEach(() => {
    vi.clearAllMocks();
  });

  it("adds one as a game", async () => {
    const tunic = seen("Tunic");
    const { onImported, list } = await openWith([tunic, seen("Hades")]);
    expect(within(list).getAllByText("Ran 25m")).toHaveLength(2);
    fireEvent.click(within(list).getAllByRole("button", { name: "Add" })[0]);
    await waitFor(() => expect(onImported).toHaveBeenCalled());
    expect(api.importDiscoveredGames).toHaveBeenCalledWith([tunic]);
    expect(within(list).queryByText("Tunic")).toBeNull();
    expect(within(list).getByText("Hades")).toBeDefined();
  });

  it("drops one added meanwhile", async () => {
    let finish = () => {};
    vi.mocked(api.discoverSteamGames).mockReturnValueOnce(new Promise((resolve) => (finish = () => resolve([]))));
    const { list } = await openWith([seen("Tunic"), seen("Hades")]);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    await screen.findByRole("status");
    fireEvent.click(within(list).getAllByRole("button", { name: "Add" })[0]);
    await waitFor(() => expect(within(list).queryByText("Tunic")).toBeNull());
    finish();
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(screen.queryByText("Tunic")).toBeNull();
    expect(screen.getByText("Hades")).toBeTruthy();
  });

  it("shows a scan after reopening", async () => {
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    let finish = () => {};
    vi.mocked(api.discoverSteamGames).mockReturnValueOnce(new Promise((resolve) => (finish = () => resolve([{ ...seen("Celeste"), source: "steam", source_id: "504230" }]))));
    const dialog = (open: boolean) => <DiscoverGamesDialog open={open} onOpenChange={() => {}} onImported={() => {}} />;
    const view = render(dialog(true));
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    await screen.findByRole("status");
    view.rerender(dialog(false));
    view.rerender(dialog(true));
    // Still looking, so no second scan starts beside it.
    expect(await screen.findByRole("status")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Start the scan" })).toBeNull();
    finish();
    expect(await screen.findByText("Celeste")).toBeTruthy();
    expect(api.discoverSteamGames).toHaveBeenCalledOnce();
  });

  it("forgets one that is no game", async () => {
    const { list } = await openWith([seen("Overlay")]);
    const changed = vi.fn();
    window.addEventListener("vaultime-seen-changed", changed);
    fireEvent.click(within(list).getByRole("button", { name: "Not a game" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Seen running" })).toBeNull());
    expect(api.ignoreProgram).toHaveBeenCalledWith("C:/Games/Overlay/Overlay.exe", "Overlay");
    expect(changed).toHaveBeenCalled();
    window.removeEventListener("vaultime-seen-changed", changed);
  });

  it("yields to scanned launcher row", async () => {
    // The launcher found the same program the list saw running.
    vi.mocked(api.discoverLauncherGames).mockResolvedValue([{ ...seen("Tunic"), source: "epic", source_id: "tunic" }]);
    await openWith([seen("Tunic")]);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    await waitFor(() => expect(screen.queryByRole("region", { name: "Seen running" })).toBeNull());
    expect(screen.getByText("Epic Games")).toBeTruthy();
  });

  it("lists once despite early scan", async () => {
    // The scan began before the list of programs seen running came.
    let read: (games: SeenGame[]) => void = () => {};
    vi.mocked(api.listSeenGames).mockImplementationOnce(() => new Promise<SeenGame[]>((resolve) => (read = resolve)));
    vi.mocked(api.discoverSteamGames).mockResolvedValueOnce([]);
    vi.mocked(api.discoverLauncherGames).mockResolvedValueOnce([]);
    vi.mocked(api.getDefaultScanPaths).mockResolvedValueOnce(["C:/Games"]);
    vi.mocked(api.discoverGames).mockResolvedValueOnce([seen("Tunic"), seen("Celeste")]);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    expect(await screen.findByText("2 games found")).toBeTruthy();

    read([seen("Tunic")]);
    const list = await screen.findByRole("region", { name: "Seen running" });
    expect(within(list).getByText("Tunic")).toBeTruthy();
    expect(screen.getAllByText("Tunic")).toHaveLength(1);
    expect(screen.getByText("1 game found")).toBeTruthy();
  });

  it("yields to a found game", async () => {
    // The found game is the same program, also while everything is scanned.
    const tunic = { ...seen("Tunic"), source: "epic", source_id: "tunic" };
    vi.mocked(api.listSeenGames).mockResolvedValue([seen("Tunic"), seen("Hades")]);
    vi.mocked(api.discoverSteamGames).mockResolvedValue([]);
    let finish = () => {};
    vi.mocked(api.discoverLauncherGames).mockReturnValueOnce(new Promise((resolve) => (finish = () => resolve([tunic]))));
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} found={{ games: [tunic], unpicked: [], added: [] }} />);
    const list = await screen.findByRole("region", { name: "Seen running" });
    expect(within(list).getByText("Hades")).toBeTruthy();
    expect(within(list).queryByText("Tunic")).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show everything" }));
    await screen.findByRole("status");
    expect(within(list).queryByText("Tunic")).toBeNull();
    finish();
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
    expect(within(screen.getByRole("region", { name: "Seen running" })).queryByText("Tunic")).toBeNull();
    expect(screen.getByText("Epic Games")).toBeTruthy();
  });

  it("leaves software it found unpicked", async () => {
    const tunic = { ...seen("Tunic"), source: "steam", source_id: "553420" };
    const wallpaper = { ...seen("Wallpaper Engine"), source: "steam", source_id: "431960" };
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    render(
      <DiscoverGamesDialog
        open
        onOpenChange={() => {}}
        onImported={() => {}}
        found={{ games: [tunic, wallpaper], unpicked: [wallpaper.executable_path], added: [] }}
      />,
    );
    const row = (title: string) => screen.getByText(title).closest("button");
    expect(row("Tunic")?.getAttribute("aria-pressed")).toBe("true");
    expect(row("Wallpaper Engine")?.getAttribute("aria-pressed")).toBe("false");
    await waitFor(() => expect(api.listSeenGames).toHaveBeenCalled());
  });

  it("no game leaves both lists", async () => {
    // A found game marked as no game also leaves Seen running.
    const tunic = { ...seen("Tunic"), source: "epic", source_id: "tunic" };
    vi.mocked(api.listSeenGames).mockResolvedValue([seen("Tunic")]);
    const changed = vi.fn();
    window.addEventListener("vaultime-seen-changed", changed);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} found={{ games: [tunic], unpicked: [], added: [] }} />);
    await waitFor(() => expect(api.listSeenGames).toHaveBeenCalled());
    fireEvent.click(await screen.findByRole("button", { name: "Not a game" }));
    await waitFor(() => expect(changed).toHaveBeenCalled());
    expect(api.ignoreProgram).toHaveBeenCalledWith(tunic.executable_path, "Tunic");
    expect(screen.queryByText("Tunic")).toBeNull();
    window.removeEventListener("vaultime-seen-changed", changed);
  });

  it("lists once across path spellings", async () => {
    // Two readers write the path of the game differently.
    const steam = { ...seen("Apex"), executable_path: "c:/program files (x86)/steam/steamapps/common/apex/r5apex.exe", source: "steam" };
    const ea = { ...seen("Apex"), executable_path: "C:\\Program Files (x86)\\Steam\\steamapps\\common\\Apex\\r5apex.exe", source: "ea" };
    vi.mocked(api.discoverSteamGames).mockResolvedValue([steam]);
    vi.mocked(api.discoverLauncherGames).mockResolvedValue([ea]);
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    expect(await screen.findByText("1 game found")).toBeTruthy();
    expect(screen.getByText("Steam")).toBeTruthy();
  });

  it("names every reported launcher", async () => {
    // A found program can also go as no game.
    const legacy = { ...seen("Hidden Lands"), executable_path: "C:/Legacy Games/Hidden Lands/HiddenLands.exe", source: "legacy" };
    vi.mocked(api.discoverSteamGames).mockResolvedValue([]);
    vi.mocked(api.discoverLauncherGames).mockResolvedValue([legacy]);
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    expect(await screen.findByText("Legacy Games")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Not a game" }));
    await waitFor(() => expect(screen.queryByText("Hidden Lands")).toBeNull());
    expect(api.ignoreProgram).toHaveBeenCalledWith(legacy.executable_path, "Hidden Lands");
  });

  it("hints when none ran", async () => {
    // The list stays away and the hint says when a program would show.
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    // A game played for a few minutes is not missing, it needs some more.
    expect(await screen.findByText(HINT)).toBeTruthy();
    expect(screen.getByRole("button", { name: "Start the scan" })).toBeDefined();
    expect(screen.queryByRole("region", { name: "Seen running" })).toBeNull();
  });

  it("list takes over the hint", async () => {
    // Once a program ran, the list says when one shows.
    await openWith([seen("Tunic")]);
    expect(screen.queryByText(HINT)).toBeNull();
    expect(screen.getByText(/ran in front for at least 10 minutes/)).toBeTruthy();
  });

  it("hints only after reading none", async () => {
    // Also when the dialog opens again.
    let read: (games: SeenGame[]) => void = () => {};
    const reading = () => new Promise<SeenGame[]>((resolve) => (read = resolve));
    vi.mocked(api.listSeenGames).mockImplementationOnce(reading);
    const { rerender } = render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    await waitFor(() => expect(api.listSeenGames).toHaveBeenCalledOnce());
    expect(screen.queryByText(HINT)).toBeNull();
    read([]);
    expect(await screen.findByText(HINT)).toBeTruthy();

    // The list of the last time says nothing about now.
    rerender(<DiscoverGamesDialog open={false} onOpenChange={() => {}} onImported={() => {}} />);
    vi.mocked(api.listSeenGames).mockImplementationOnce(reading);
    rerender(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    await waitFor(() => expect(api.listSeenGames).toHaveBeenCalledTimes(2));
    expect(screen.queryByText(HINT)).toBeNull();
    read([seen("Tunic")]);
    expect(await screen.findByRole("region", { name: "Seen running" })).toBeTruthy();
    expect(screen.queryByText(HINT)).toBeNull();
  });

  it("logs an unreadable seen list", async () => {
    // The dialog says nothing of the programs seen running then.
    vi.mocked(api.listSeenGames).mockRejectedValue(new Error("the database is locked"));
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    await waitFor(() => expect(warn).toHaveBeenCalledWith("reading the programs seen running failed: The database is locked"));
    expect(screen.queryByText(HINT)).toBeNull();
    expect(screen.queryByRole("region", { name: "Seen running" })).toBeNull();
    expect(screen.getByRole("button", { name: "Start the scan" })).toBeDefined();
  });

  it("opens with scan in focus", async () => {
    // So Enter starts the scan.
    vi.mocked(api.listSeenGames).mockResolvedValue([seen("Hidden Lands")]);
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    const scan = screen.getByRole("button", { name: "Start the scan" });
    await waitFor(() => expect(document.activeElement).toBe(scan));
  });
});

describe("a scan in Discover", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    vi.mocked(api.listSeenGames).mockResolvedValue([]);
    vi.mocked(api.discoverSteamGames).mockResolvedValue([]);
    vi.mocked(api.discoverLauncherGames).mockResolvedValue([]);
    vi.mocked(api.getDefaultScanPaths).mockResolvedValue([]);
  });

  it("reports nothing found when done", async () => {
    // While it runs it says it looks, also when scanned again.
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    expect(await screen.findByText("No games found. You can still add any game by hand.")).toBeTruthy();

    let finish = () => {};
    vi.mocked(api.discoverSteamGames).mockReturnValueOnce(new Promise((resolve) => (finish = () => resolve([]))));
    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));
    expect((await screen.findByRole("status")).textContent).toContain("looking through the usual game folders");
    expect(screen.queryByText(/No games found/)).toBeNull();

    finish();
    expect(await screen.findByText("No games found. You can still add any game by hand.")).toBeTruthy();
    expect(screen.queryByRole("status")).toBeNull();
  });

  it("names no drives", async () => {
    // Only a scan on Windows looks through every drive.
    let finish = () => {};
    vi.mocked(api.discoverSteamGames).mockReturnValueOnce(new Promise((resolve) => (finish = () => resolve([]))));
    render(<DiscoverGamesDialog open onOpenChange={() => {}} onImported={() => {}} />);
    expect(screen.getByText("Finds the games your launchers installed and looks through the usual game folders.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Start the scan" }));
    await screen.findByRole("status");
    expect(screen.getByRole("dialog").textContent).not.toMatch(/drive/i);
    finish();
    await waitFor(() => expect(screen.queryByRole("status")).toBeNull());
  });
});
