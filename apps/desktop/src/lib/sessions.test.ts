// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { MINUTE_MS } from "@/lib/constants";
import { at, session } from "@/test/sessions";
import { countsAsPlay, lineOfCopies, sessionLines, showAllLines } from "./sessions";

describe("lineOfCopies", () => {
  it("maps each copy to its line", () => {
    const lines = lineOfCopies({ evening: ["phone-a", "phone-b"], night: ["phone-c"] });
    expect(Object.fromEntries(lines)).toEqual({ "phone-a": "evening", "phone-b": "evening", "phone-c": "night" });
    expect(lines.get("evening")).toBeUndefined();
  });
});

describe("countsAsPlay", () => {
  it("reads what the core tells", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30, { counts_as_play: true }))).toBe(true);
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30, { counts_as_play: false }))).toBe(false);
  });

  it("skips a copy that counts nothing", () => {
    // Its record holds all of the play, which counts in another copy.
    const copy = session(at(2026, 10, 5, 18), 30, { copy_overlap_ms: 30 * MINUTE_MS });
    expect(copy.record_runtime_ms).toBe(30 * MINUTE_MS);
    expect(countsAsPlay(copy)).toBe(false);
    const open = session(at(2026, 10, 5, 18), 30, { ended_at_wall: null, copy_overlap_ms: 30 * MINUTE_MS });
    expect(countsAsPlay(open)).toBe(false);
  });

  it("counts an open session just started", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 0, { ended_at_wall: null }))).toBe(true);
  });

  it("skips time all taken out", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 0))).toBe(false);
  });
});

describe("showAllLines", () => {
  it("counts only lines that are play", () => {
    // A launcher's run that a game set aside whole beside one that counts.
    const aside = session(at(2026, 10, 5, 18), 30, { id: "aside", set_aside_ms: 30 * MINUTE_MS });
    const played = session(at(2026, 10, 5, 19), 30, { id: "played" });
    expect(showAllLines([aside, played])).toBe("Show all 1 session");
    expect(showAllLines([aside])).toBe("Show all");
  });
});

describe("sessionLines", () => {
  it("folds copy into counting line", () => {
    const counting = session(at(2026, 11, 30, 18, 0), 50, { id: "counting" });
    const copy = session(at(2026, 11, 30, 18, 0), 30, { id: "copy", copy_overlap_ms: 30 * MINUTE_MS });
    const lost = session(at(2026, 11, 29, 18, 0), 30, { id: "lost", copy_overlap_ms: 30 * MINUTE_MS });
    const other = session(at(2026, 11, 28, 18, 0), 20, { id: "other", game_id: "game-2" });
    const own = { session_id: "copy", counts_first: true };
    const folded = { lines: { counting: ["copy"] }, unshown: new Set(["lost"]), own: { counting: own }, corrects: {} };
    const { lines, copiesOf, ownCopyOf } = sessionLines(
      [copy, other, lost, counting],
      folded,
      (each) => each.game_id === "game-1",
    );
    expect(lines.map((line) => line.id)).toEqual(["counting"]);
    expect(copiesOf("counting")).toEqual([copy]);
    expect(ownCopyOf("counting")).toEqual(own);
  });
});
