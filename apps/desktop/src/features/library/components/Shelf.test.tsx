// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it } from "vitest";
import type { GameSummary } from "@/features/library/library-context";
import { DAY_MS, HOUR_MS } from "@/lib/constants";
import type { LeftOff } from "@/lib/pick-up";
import type { GameStatus } from "@/lib/types";
import { at, session } from "@/test/sessions";
import { Shelf } from "./Shelf";

/** A game with the parts of its summary the row reads. */
function summary(
  id: string,
  status: GameStatus | null,
  lastPlayedAt: string | null,
  { totalMs = 0, earlierMs = 0 }: { totalMs?: number; earlierMs?: number } = {},
): GameSummary {
  return {
    game: { id, title: `Game ${id}` },
    cover: null,
    status,
    lastPlayedAt,
    totalMs,
    earlier: earlierMs > 0 ? { earlier_ms: earlierMs, last_played_at: null } : null,
  } as unknown as GameSummary;
}

/** The day the row is drawn on. */
const TODAY = new Date(2026, 11, 15);

/** The row of `games`, with `playing` running and how each was left in `leftOff`. */
function row(games: GameSummary[], leftOff = new Map<string, LeftOff>(), playing = new Set<string>()) {
  render(
    <MemoryRouter>
      <Shelf
        games={games}
        playing={playing}
        leftOff={leftOff}
        before={{}}
        today={TODAY}
        totalCount={games.length}
        onShowAll={() => {}}
      />
    </MemoryRouter>,
  );
}

/** What a screen reader hears of the cover of `title`: its name and its description. */
function heard(title: string): string {
  const link = screen.getByRole("link", { name: title });
  const caption = document.getElementById(link.getAttribute("aria-describedby") ?? "");
  return caption?.textContent?.replace(/\s+/g, " ") ?? "";
}

describe("the row to pick up", () => {
  it("describes a cover by its caption", () => {
    // Named by the title alone, the status, when, hours and note as its description.
    const line = session(at(2026, 12, 10, 20), 83, { id: "line", game_id: "a" });
    row([summary("a", "playing", line.ended_at_wall, { totalMs: 30 * HOUR_MS })], new Map([["a", { line, note: "At the bridge." }]]));
    expect(heard("Game a")).toMatch(/^Playing, .+, 30h, “At the bridge\.”$/);
  });

  it("names the status on hover", () => {
    // Its icon says it to the eye as the caption says it to a screen reader.
    row([summary("a", "on_hold", null)]);
    expect(screen.getByTitle("On hold").textContent).toBe("On hold, ");
  });

  it("words the line without a note", () => {
    const line = session(at(2026, 12, 10, 20), 83, { id: "line", game_id: "a" });
    row([summary("a", null, line.ended_at_wall, { totalMs: 30 * HOUR_MS })], new Map([["a", { line, note: null }]]));
    expect(heard("Game a")).toMatch(/, 1h 23m$/);
    expect(heard("Game a")).not.toMatch(/^Playing/);
  });

  it("says nothing more while playing", () => {
    const line = session(at(2026, 12, 10, 20), 83, { id: "line", game_id: "a" });
    row([summary("a", "on_hold", line.ended_at_wall, { totalMs: HOUR_MS })], new Map([["a", { line, note: "Hm." }]]), new Set(["a"]));
    expect(heard("Game a")).toBe("On hold, Playing now, 1h");
  });

  it("says a game in progress waits", () => {
    // Played last 70 days ago and set to Playing, so its hours give way.
    const last = new Date(TODAY.getTime() - 70 * DAY_MS).toISOString();
    const line = session(last, 50, { id: "line", game_id: "a" });
    row([summary("a", "playing", last, { totalMs: 30 * HOUR_MS })], new Map([["a", { line, note: "At the bridge." }]]));
    expect(heard("Game a")).toMatch(/^Playing, Not played since \S+( \d{4})?, “At the bridge\.”$/);
  });

  it("tells unplayed from earlier play", () => {
    row([summary("a", "playing", null), summary("b", "playing", null, { totalMs: 40 * HOUR_MS, earlierMs: 40 * HOUR_MS })]);
    expect(heard("Game a")).toBe("Playing, Not played yet");
    expect(heard("Game b")).toBe("Playing, Played before Vaultime, 40h");
  });
});
