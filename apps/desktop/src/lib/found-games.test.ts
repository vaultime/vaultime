// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import type { DiscoveredGame } from "@/lib/types";
import { addedGamesText, foundGamesText, offeredPaths, otherDialogOpen } from "./found-games";

function found(title: string, alreadyAdded = false): DiscoveredGame {
  return {
    title,
    executable_path: `C:/Games/${title}/${title}.exe`,
    install_folder: `C:/Games/${title}`,
    source: "steam",
    source_id: null,
    already_added: alreadyAdded,
    same_game: null,
  };
}

describe("offeredPaths", () => {
  it("leaves out games in library", () => {
    expect(offeredPaths([found("Celeste"), found("Balatro", true)])).toEqual([
      "C:/Games/Celeste/Celeste.exe",
      "C:/Games/Celeste",
    ]);
  });

  it("names a program without its folder", () => {
    expect(offeredPaths([{ ...found("Celeste"), install_folder: null }])).toEqual(["C:/Games/Celeste/Celeste.exe"]);
  });

  it("names only a scan's program", () => {
    // Its folder is only where the program lies, and may hold other games.
    expect(offeredPaths([{ ...found("Celeste"), source: "folder_scan" }])).toEqual(["C:/Games/Celeste/Celeste.exe"]);
  });
});

describe("otherDialogOpen", () => {
  it("waits for other dialogs", () => {
    // Dialogs opened through the address or the palette count.
    expect(otherDialogOpen(new URLSearchParams("discover=1"), false)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams("add=1"), false)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams("share=1"), false)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams("shortcuts=1"), false)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams("do=backup"), false)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams(""), true)).toBe(true);
    expect(otherDialogOpen(new URLSearchParams("tab=all"), false)).toBe(false);
  });
});

describe("foundGamesText", () => {
  it("speaks of several games", () => {
    const text = foundGamesText({ games: [found("Celeste"), found("Balatro")], unpicked: [], added: [] });
    expect(text.title).toBe("New games found");
    expect(text.description).toContain("These are installed but not in your library yet.");
  });

  it("speaks of one game alone", () => {
    const text = foundGamesText({ games: [found("Celeste")], unpicked: [], added: [] });
    expect(text.title).toBe("A new game found");
    expect(text.description).toContain("This is installed but not in your library yet.");
  });
});

describe("addedGamesText", () => {
  it("speaks of one game or several", () => {
    expect(addedGamesText(1)).toContain("its play counts from when it was added");
    expect(addedGamesText(2)).toContain("their play counts from when they were added");
  });
});
