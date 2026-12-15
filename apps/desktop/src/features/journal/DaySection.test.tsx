// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType, ReactNode } from "react";
import { act, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { LibraryContext, RunningStore, RunningStoreContext, type GameSummary } from "@/features/library/library-context";
import { HOUR_MS, MINUTE_MS } from "@/lib/constants";
import type { LineMark } from "@/lib/marks";
import { continuedAmounts } from "@/lib/session-lines";
import { formatSpanOnDay, startOfDay, toDayKey } from "@/lib/time";
import type { DayShare, Session } from "@/lib/types";
import { ContinuedAmounts, DaySection, SessionCard } from "./DaySection";

/** A session that began late on the 17th and runs on past midnight. */
const evening = {
  id: "evening",
  game_id: "game",
  started_at_wall: new Date(2026, 10, 17, 23, 20).toISOString(),
  ended_at_wall: null,
  record_runtime_ms: HOUR_MS,
  record_active_ms: HOUR_MS,
  record_idle_ms: 0,
  counted_runtime_ms: HOUR_MS,
  counted_active_ms: HOUR_MS,
  counted_idle_ms: 0,
} as Session;

const share = (day: string, runtimeMs: number, fromBefore: boolean) =>
  ({ day, start_ms: 0, end_ms: 0, runtime_ms: runtimeMs, from_before: fromBefore, into_next: !fromBefore }) as DayShare;
const shares = [share("2026-11-17", 40 * MINUTE_MS, false), share("2026-11-18", 20 * MINUTE_MS, true)];

function running(store: RunningStore, children: ReactNode) {
  return render(<RunningStoreContext.Provider value={store}>{children}</RunningStoreContext.Provider>);
}

/**
 * The day `day` of the journal with `played`, which counts on the days of
 * `shares`, with the copies of its play folded into its line, the copies a
 * correction wrote among them and the notes.
 */
function dayOf(
  day: Date,
  played: Session,
  shares: DayShare[],
  startedHere: boolean,
  {
    copies = [],
    corrections,
    notes = {},
    marks = [],
  }: { copies?: Session[]; corrections?: Record<string, string>; notes?: Record<string, string>; marks?: LineMark[] } = {},
) {
  const library = { devices: [], thisDeviceId: "desktop", links: [], unchecked: new Set<string>() };
  const here = shares.find((each) => each.day === toDayKey(day));
  const start = day.getTime() + 23 * HOUR_MS;
  const part = { session_id: played.id, game_id: played.game_id, start_ms: start, open_start: false, open_end: false };
  return render(
    <LibraryContext.Provider value={library as unknown as NonNullable<ContextType<typeof LibraryContext>>}>
      <RunningStoreContext.Provider value={new RunningStore()}>
        <DaySection
          day={{
            start: day,
            sessionIds: startedHere ? [played.id] : [],
            parts: [{ ...part, end_ms: start + (here?.runtime_ms ?? 0) }],
            runs: [],
            groups: [],
            changes: [],
            playedMs: 0,
          }}
          byGame={new Map([[played.game_id, { game: { title: "Hades" } } as GameSummary]])}
          beforeOf={() => undefined}
          sessionsById={new Map([[played.id, played]])}
          sharesOf={() => shares}
          copiesOf={(id) => (id === played.id ? copies : [])}
          ownCopyOf={() => undefined}
          corrections={corrections}
          markOf={() => "red"}
          fillOf={() => "red"}
          events={[]}
          notes={notes}
          onSaveNote={async () => {}}
          onCorrected={() => {}}
          marksOf={(id, dayKey) => (id === played.id && dayKey === toDayKey(day) ? marks : [])}
          screenshotsOf={() => undefined}
          onOpenScreenshot={() => {}}
          flashed={false}
          linked={null}
          onLink={() => {}}
          onJump={() => {}}
        />
      </RunningStoreContext.Provider>
    </LibraryContext.Provider>,
  );
}

describe("a session the clock was set back in", () => {
  // Begun at 00:05 on the 18th, the clock set back half an hour, played to 00:30.
  const back = {
    ...evening,
    started_at_wall: new Date(2026, 10, 18, 0, 5).toISOString(),
    ended_at_wall: new Date(2026, 10, 18, 0, 30).toISOString(),
  };
  // Its play from 23:40 to midnight on the 17th and from midnight to 00:30.
  const backShares = [
    { ...share("2026-11-17", 20 * MINUTE_MS, false), start_ms: +new Date(2026, 10, 17, 23, 40), end_ms: +new Date(2026, 10, 18) },
    { ...share("2026-11-18", 30 * MINUTE_MS, true), start_ms: +new Date(2026, 10, 18), end_ms: +new Date(2026, 10, 18, 0, 30) },
  ];
  const text = (element: HTMLElement) => element.textContent?.replace(/\s+/g, " ") ?? "";

  it("names the day before it began", () => {
    const { container } = dayOf(new Date(2026, 10, 18), back, backShares, true);
    expect(text(container)).toContain("The clock was set back, so 20m of it counted on Tuesday.");
    expect(text(container)).not.toContain("after midnight");
  });

  it("explains counting a day early", () => {
    const { container } = dayOf(new Date(2026, 10, 17), back, backShares, false);
    expect(text(container)).toMatch(/counts here( in part)?, as the clock was set back\./);
    expect(text(container)).not.toContain("Still in");
    const day = new Date(2026, 10, 17);
    expect(text(container)).toContain(formatSpanOnDay(new Date(2026, 10, 17, 23, 40), new Date(2026, 10, 18, 0, 30), day));
  });

  it("joins only adjoining days", () => {
    // Shares on the 4th to the 6th and the 10th, set back over a week, and on the 17th.
    const apart = ["2026-11-04", "2026-11-05", "2026-11-06", "2026-11-10", "2026-11-17"].map((day) =>
      share(day, 5 * MINUTE_MS, false),
    );
    const { container } = dayOf(new Date(2026, 10, 18), back, [...apart, backShares[1]], true);
    expect(text(container)).toContain("so 25m of it counted on 4 November to 6 November, 10 November and Tuesday.");
  });
});

describe("a line with a copy folded in", () => {
  it("shows the copy's note", () => {
    // The phone read the play again after a restore, and the note was left on that read.
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    const copy = { ...played, id: "read-again", counted_runtime_ms: 0, counts_as_play: false };
    const notes = { [played.id]: "Its own words.", [copy.id]: "Left on the copy." };
    dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true, { copies: [copy], notes });
    const shown = screen.getAllByText(/^“.+”$/).map((note) => note.textContent);
    expect(shown).toEqual(["“Its own words.”", "“Left on the copy.”"]);
  });

  it("shows a note once", () => {
    // Both reads carry the same words.
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    const copy = { ...played, id: "read-again", counted_runtime_ms: 0, counts_as_play: false };
    const notes = { [played.id]: "Same words.", [copy.id]: "Same words." };
    dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true, { copies: [copy], notes });
    expect(screen.getAllByText("“Same words.”")).toHaveLength(1);
  });

  it("skips another game's note", () => {
    // One phone app can stand for two games, and its copy then folds into the other's line.
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    const copy = { ...played, id: "read-again", game_id: "other-game", counted_runtime_ms: 0, counts_as_play: false };
    const notes = { [copy.id]: "About the other game." };
    dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true, { copies: [copy], notes });
    expect(screen.queryByText("“About the other game.”")).toBeNull();
  });

  it("tells corrections from reads", () => {
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    const copy = { ...played, id: "first-read", counted_runtime_ms: 0, counts_as_play: false };
    const day = (corrections: Record<string, string>) =>
      dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true, { copies: [copy], corrections });
    // The line is the copy a correction wrote of the first read.
    const corrected = day({ [played.id]: copy.id });
    expect(screen.getByText("Corrected from the first read of this play, counted once.")).toBeTruthy();
    expect(screen.queryByText(/after a restore/)).toBeNull();
    corrected.unmount();
    day({});
    expect(screen.getByText("Read again after a restore, counted once.")).toBeTruthy();
  });
});

describe("the marks of a line", () => {
  const mark = { kind: "hours", hours: 250, mark: { game_id: "game", session_id: "evening", day: "2026-11-18", what: { kind: "hours", hours: 250 } } } as const;
  // The sentence of each row, past its seal, a drawing whose number screen readers skip.
  const items = () => screen.queryAllByRole("listitem").map((item) => item.lastElementChild?.textContent);

  it("hang under the line", () => {
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true, {
      marks: [mark, { kind: "longest_week" }],
    });
    expect(screen.getByRole("list", { name: "Marks" })).toBeTruthy();
    expect(items()).toEqual(["You passed two hundred fifty hours in Hades.", "The longest session of the week."]);
  });

  it("hang under the later day", () => {
    // Passed after midnight, the mark hangs under the line of the 18th.
    const late = { ...evening, ended_at_wall: new Date(2026, 10, 18, 0, 20).toISOString() };
    const parts = [share("2026-11-17", 40 * MINUTE_MS, false), share("2026-11-18", 20 * MINUTE_MS, true)];
    const { container } = dayOf(new Date(2026, 10, 18), late, parts, false, { marks: [mark] });
    expect(container.textContent).toContain("Still in");
    expect(items()).toEqual(["You passed two hundred fifty hours in Hades."]);
  });

  it("leave unmarked lines alone", () => {
    const played = { ...evening, ended_at_wall: new Date(2026, 10, 17, 23, 50).toISOString() };
    dayOf(new Date(2026, 10, 17), played, [share("2026-11-17", 30 * MINUTE_MS, false)], true);
    expect(screen.queryByRole("list", { name: "Marks" })).toBeNull();
  });
});

describe("the line on a later day", () => {
  it("runs from where it began", () => {
    // From 23:20 on the 17th to 00:20, its part of the 18th from midnight.
    const late = { ...evening, ended_at_wall: new Date(2026, 10, 18, 0, 20).toISOString() };
    const parts = [
      { ...share("2026-11-17", 40 * MINUTE_MS, false), start_ms: +new Date(2026, 10, 17, 23, 20), end_ms: +new Date(2026, 10, 18) },
      { ...share("2026-11-18", 20 * MINUTE_MS, true), start_ms: +new Date(2026, 10, 18), end_ms: +new Date(2026, 10, 18, 0, 20) },
    ];
    const day = new Date(2026, 10, 18);
    const { container } = dayOf(day, late, parts, false);
    const shown = container.textContent ?? "";
    expect(shown).toContain(formatSpanOnDay(new Date(2026, 10, 17, 23, 20), new Date(2026, 10, 18, 0, 20), day));
  });
});

describe("a session past midnight in the journal", () => {
  it("card follows the latest poll", () => {
    // While it runs the card shows all of the session, not only its day.
    const store = new RunningStore();
    running(
      store,
      <SessionCard session={evening} shares={shares} day={new Date(2026, 10, 18)} title="Hades" mark="red" style={{}} />,
    );
    expect(screen.getByText("So far")).toBeTruthy();
    expect(screen.getByText("1h 00m")).toBeTruthy();

    act(() => store.set([{ ...evening, counted_runtime_ms: 2 * HOUR_MS }]));
    expect(screen.getByText("2h 00m")).toBeTruthy();
    expect(screen.queryByText("1h 00m")).toBeNull();
  });

  it("dates from its first day", () => {
    // Begun at 00:05 on the 18th, the clock set back an hour, ended at 23:30 the day before.
    const start = new Date(2026, 10, 18, 0, 5);
    const end = new Date(2026, 10, 17, 23, 30);
    const back = { ...evening, started_at_wall: start.toISOString(), ended_at_wall: end.toISOString() };
    running(
      new RunningStore(),
      <SessionCard session={back} shares={shares} day={new Date(2026, 10, 17)} title="Hades" mark="red" style={{}} />,
    );
    expect(screen.getByText(formatSpanOnDay(start, end, startOfDay(start)))).toBeTruthy();
  });

  it("weighs part after midnight live", () => {
    // The part counts against the whole as of the latest poll.
    // Durations keep together with no-break spaces, which queries read as spaces.
    const shown = (wholeMs: number) => continuedAmounts(20 * MINUTE_MS, wholeMs, true).replace(/\s+/g, " ");
    const store = new RunningStore();
    running(store, <ContinuedAmounts share={shares[1]} stored={evening} />);
    expect(screen.getByText(shown(HOUR_MS))).toBeTruthy();

    act(() => store.set([{ ...evening, counted_runtime_ms: 2 * HOUR_MS }]));
    expect(screen.getByText(shown(2 * HOUR_MS))).toBeTruthy();
  });
});
