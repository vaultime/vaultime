// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { HOUR_MS, MINUTE_MS, SECOND_MS } from "@/lib/constants";
import type { Session } from "@/lib/types";
import { phraseString } from "@/test/phrases";
import { estimatePlayBefore } from "@/test/play-estimates";
import { at, event, session } from "@/test/sessions";
import {
  afterMidnightLead,
  beganWords,
  continuedAmounts,
  continuedPhrase,
  type ContinuedPhrase,
  copiesNote,
  countedWithCopyNote,
  describeSession,
  sessionAmounts,
  type SessionContext,
  sessionTrustNote,
  setBackLead,
} from "./session-lines";

/** Every way a session can be put, found by giving it other ids. */
/**
 * The wordings of `base` under ids that vary, with what its game's play held
 * before it worked out from `gameSessions` as the core sends it.
 */
function wordings(
  base: Session,
  { gameSessions, earlierMs, ...context }: SessionContext & { gameSessions?: Session[]; earlierMs?: number } = {},
): Set<string> {
  return new Set(
    Array.from({ length: 40 }, (_, index) => {
      const variant = { ...base, id: `variant-${index}` };
      const before =
        context.before ??
        (gameSessions &&
          estimatePlayBefore(
            [variant],
            gameSessions.map((other) => (other.id === base.id ? variant : other)),
            { [base.game_id]: earlierMs ?? 0 },
          )[variant.id]);
      return phraseString(describeSession(variant, { ...context, before }));
    }),
  );
}

describe("describeSession", () => {
  it("reads length and time of day", () => {
    expect(wordings(session(at(2026, 9, 29, 9, 0), 10))).toEqual(
      new Set(["A quick look in the morning", "A few minutes in the morning", "A brief morning visit"]),
    );
    expect(wordings(session(at(2026, 9, 29, 14, 0), 50))).toEqual(
      new Set(["A short afternoon session", "Fifty minutes in the afternoon", "An afternoon round"]),
    );
    expect(wordings(session(at(2026, 9, 29, 23, 30), 45))).toEqual(
      new Set(["A short session late at night", "Forty-five minutes late at night", "A late night round"]),
    );
    expect(wordings(session(at(2026, 9, 29, 15, 0), 90))).toEqual(
      new Set(["An afternoon session", "An hour and a half in the afternoon", "An afternoon of play"]),
    );
    expect(wordings(session(at(2026, 9, 29, 20, 12), 150))).toEqual(
      new Set(["A long evening", "Most of the evening", "Two and a half hours in the evening"]),
    );
    expect(wordings(session(at(2026, 9, 29, 18, 0), 300))).toEqual(
      new Set(["A marathon evening", "A whole evening of play", "Five hours in one go"]),
    );
  });

  it("names weekend and small hours", () => {
    expect(wordings(session(at(2026, 10, 3, 15, 0), 90))).toContain("A Saturday afternoon of play");
    expect(wordings(session(at(2026, 10, 4, 2, 0), 90))).toEqual(
      new Set(["A late night session", "An hour and a half in the small hours", "A Saturday night of play"]),
    );
  });

  it("same session keeps same words", () => {
    const evening = session(at(2026, 9, 29, 20, 12), 150);
    expect(describeSession(evening)).toEqual(describeSession({ ...evening }));
  });

  it("puts the game in italics", () => {
    const evening = session(at(2026, 9, 29, 20, 12), 150);
    expect(wordings(evening, { gameTitle: "Elden Ring" })).toEqual(
      new Set(["A long evening in Elden Ring", "Most of the evening in Elden Ring", "Two and a half hours deep in Elden Ring"]),
    );
    expect(describeSession(evening, { gameTitle: "Elden Ring" }).em).toBe("Elden Ring");
    const live = { ...evening, ended_at_wall: null };
    expect(describeSession(live)).toEqual({ before: "Playing now" });
    expect(describeSession(live, { gameTitle: "Elden Ring" })).toEqual({ before: "Playing ", em: "Elden Ring", after: " now" });
  });

  it("says no play counted", () => {
    // A correction took all of its time out.
    const discarded = session(at(2026, 9, 29, 20, 12), 165, { record_runtime_ms: 0, record_active_ms: 0, record_idle_ms: 0 });
    expect(describeSession(discarded)).toEqual({ before: "No play counted" });
    expect(phraseString(describeSession(discarded, { gameTitle: "Elden Ring" }))).toBe("No play counted for Elden Ring");
  });

  describe("with the other sessions of the game", () => {
    const gameTitle = "Hades II";
    const earlier = session(at(2026, 9, 25, 20, 0), 60);

    it("notes first session", () => {
      // Play from before Vaultime makes it no first one.
      const first = session(at(2026, 9, 29, 20, 0), 15);
      expect(wordings(first, { gameTitle, gameSessions: [first] })).toEqual(
        new Set(["A first look at Hades II", "First steps in Hades II"]),
      );
      const long = session(at(2026, 9, 29, 20, 0), 150);
      expect(wordings(long, { gameTitle, gameSessions: [long] })).toEqual(new Set(["A first evening in Hades II"]));
      expect(wordings(first, { gameTitle, gameSessions: [first], earlierMs: 10 * HOUR_MS })).toContain(
        "A quick look at Hades II in the evening",
      );
    });

    it("notes hour mark passed", () => {
      // Play from before Vaultime counts toward the mark.
      const before = session(at(2026, 9, 25, 20, 0), 9 * 60);
      const past = session(at(2026, 9, 29, 20, 0), 90);
      expect(wordings(past, { gameTitle, gameSessions: [before, past] })).toEqual(
        new Set(["Hades II passed ten hours", "Past ten hours in Hades II"]),
      );
      expect(wordings(past, { gameSessions: [before, past], earlierMs: 90 * HOUR_MS })).toEqual(
        new Set(["Past a hundred hours", "A hundred hours reached"]),
      );
      // Time a copy shared with another one counts once, as in the totals.
      const shared = { ...past, counted_runtime_ms: 30 * MINUTE_MS };
      expect(wordings(shared, { gameTitle, gameSessions: [before, shared] })).not.toContain("Hades II passed ten hours");
    });

    it("notes a return after a break", () => {
      const back = session(at(2026, 9, 29, 20, 0), 60);
      const away = (start: string) => wordings(back, { gameTitle, gameSessions: [session(start, 60), back] });
      expect(away(at(2026, 9, 10, 20, 0))).toEqual(
        new Set(["Back to Hades II after two weeks", "A return to Hades II after two weeks"]),
      );
      expect(away(at(2026, 6, 15, 20, 0))).toContain("Back to Hades II after three months");
      expect(away(at(2025, 8, 1, 20, 0))).toContain("Back to Hades II after over a year");
    });

    it("notes game left running", () => {
      // Only a long session gets the line about the evening.
      const open = session(at(2026, 9, 29, 19, 0), 150, { record_active_ms: 20 * MINUTE_MS, record_idle_ms: 130 * MINUTE_MS });
      expect(wordings(open, { gameTitle, gameSessions: [earlier, open] })).toEqual(
        new Set(["Hades II stayed open through the evening", "Hades II ran mostly on its own"]),
      );
      const short = session(at(2026, 9, 29, 23, 0), 30, { record_active_ms: 10 * MINUTE_MS, record_idle_ms: 20 * MINUTE_MS });
      expect(wordings(short, { gameTitle, gameSessions: [earlier, short] })).toEqual(
        new Set(["Hades II ran mostly on its own"]),
      );
    });

    it("notes the longest session yet", () => {
      const before = [21, 22, 23, 24, 25].map((day) => session(at(2026, 9, day, 20, 0), 60));
      const long = session(at(2026, 9, 29, 19, 0), 150);
      expect(wordings(long, { gameTitle, gameSessions: [...before, long] })).toEqual(
        new Set(["Your longest session of Hades II yet", "Two and a half hours of Hades II, your longest yet"]),
      );
      expect(wordings(long, { gameTitle, gameSessions: [...before.slice(1), long] })).toContain(
        "A long evening in Hades II",
      );
      expect(wordings(long, { gameTitle, gameSessions: [...before, long], earlierMs: 300 * HOUR_MS })).toContain(
        "A long evening in Hades II",
      );
    });

    it("notes midnight play, another round", () => {
      // The other round falls on the same day.
      const late = session(at(2026, 9, 29, 23, 0), 90);
      expect(wordings(late, { gameTitle, gameSessions: [earlier, late] })).toEqual(
        new Set(["Into the small hours with Hades II", "Past midnight in Hades II"]),
      );
      // Slept through: started late, the clock says morning, but only 35 minutes counted.
      const slept = session(at(2026, 9, 29, 23, 50), 35, { ended_at_wall: at(2026, 9, 30, 9, 30) });
      expect(wordings(slept, { gameTitle, gameSessions: [earlier, slept] })).not.toContain("Past midnight in Hades II");
      const afternoon = session(at(2026, 9, 29, 14, 0), 60);
      const again = session(at(2026, 9, 29, 20, 0), 40);
      expect(wordings(again, { gameTitle, gameSessions: [earlier, afternoon, again] })).toEqual(
        new Set(["Another round of Hades II", "Back to Hades II for another go"]),
      );
    });

    it("words line from core alone", () => {
      // The core's read stands in for the game's other sessions.
      const long = session(at(2026, 9, 29, 19, 0), 150);
      const read = {
        sessions_count: 5,
        counted_ms: 5 * HOUR_MS,
        longest_ms: HOUR_MS,
        previous_start: at(2026, 9, 25, 20, 0),
        previous_end: at(2026, 9, 25, 21, 0),
        earlier_ms: 0,
      };
      expect(wordings(long, { gameTitle, before: read })).toEqual(
        new Set(["Your longest session of Hades II yet", "Two and a half hours of Hades II, your longest yet"]),
      );
      // Without it the line words only the session.
      expect(wordings(long, { gameTitle })).toContain("A long evening in Hades II");
    });
  });
});

describe("sessionAmounts", () => {
  it("lists runtime, active and idle time", () => {
    const played = session(at(2026, 9, 29, 22, 10), 72, { record_active_ms: 65 * MINUTE_MS, record_idle_ms: 7 * MINUTE_MS });
    expect(sessionAmounts(played)).toBe("1h 12m in all, 1h 05m active, 7m idle");
  });

  it("shortens all active or idle", () => {
    expect(sessionAmounts(session(at(2026, 9, 29, 22, 10), 72))).toBe("1h 12m, all of it active");
    const idle = session(at(2026, 9, 29, 22, 10), 72, { record_active_ms: 0, record_idle_ms: 72 * MINUTE_MS });
    expect(sessionAmounts(idle)).toBe("1h 12m, all of it idle");
    const discarded = session(at(2026, 9, 29, 22, 10), 72, { record_runtime_ms: 0, record_active_ms: 0, record_idle_ms: 0 });
    expect(sessionAmounts(discarded)).toBe("0m in all, 0m active, 0m idle");
  });

  it("says under a minute", () => {
    const short = session(at(2026, 9, 29, 22, 10), 72, { record_runtime_ms: 45_000, record_active_ms: 45_000, record_idle_ms: 0 });
    expect(sessionAmounts(short)).toBe("Under a minute");
  });

  it("keeps idle under a minute", () => {
    // 340 s with 40 s idle, as a crash left it.
    const played = session(at(2026, 9, 29, 22, 10), 72, { record_runtime_ms: 340_000, record_active_ms: 300_000, record_idle_ms: 40_000 });
    expect(sessionAmounts(played)).toBe("5m in all, 5m active, under a minute idle");
    const resting = session(at(2026, 9, 29, 22, 10), 72, { record_active_ms: 30_000, record_idle_ms: 72 * MINUTE_MS - 30_000 });
    expect(sessionAmounts(resting)).toBe("1h 12m in all, under a minute active, 1h 11m idle");
  });
});

describe("play past midnight", () => {
  // Saturday 22:40 to Sunday 02:15.
  const late = session(at(2026, 10, 17, 22, 40), 215, { id: "late" });
  const sunday = new Date(2026, 9, 18);

  it("names when continued session began", () => {
    expect(beganWords(new Date(2026, 9, 17, 22, 40), sunday)).toBe("Saturday night");
    expect(beganWords(new Date(2026, 9, 17, 19, 0), sunday)).toBe("Saturday evening");
    expect(beganWords(new Date(2026, 9, 17, 2, 0), sunday)).toBe("early Saturday");
    expect(beganWords(new Date(2026, 9, 3, 20, 0), sunday)).toBe("3 October");
  });

  it("words next day as continuing", () => {
    // The part on the next day reads as the same session.
    const lines = new Set(
      Array.from({ length: 20 }, (_, index) => {
        const phrase = continuedPhrase({ ...late, id: `late-${index}` }, "Elden Ring", sunday);
        return `${phrase.before}${phrase.em}${phrase.middle}[${phrase.link}]${phrase.after}`;
      }),
    );
    expect(lines).toEqual(
      new Set(["Still in Elden Ring from [Saturday night]", "Elden Ring, carried on from [Saturday night]"]),
    );
    expect(continuedPhrase(late, "Elden Ring", sunday)).toEqual(continuedPhrase(late, "Elden Ring", sunday));
  });

  it("says all day or running", () => {
    const text = (phrase: ContinuedPhrase) =>
      `${phrase.before}${phrase.em}${phrase.middle}[${phrase.link}]${phrase.after}`;
    expect([
      "Still in Stardew Valley from [Saturday night], all through the day",
      "Stardew Valley ran on all day, open since [Saturday night]",
    ]).toContain(text(continuedPhrase(late, "Stardew Valley", sunday, { throughDay: true })));
    expect([
      "Still playing Elden Ring from [Saturday night]",
      "Elden Ring has been running since [Saturday night]",
    ]).toContain(text(continuedPhrase({ ...late, ended_at_wall: null }, "Elden Ring", sunday)));
  });

  it("says why it counts earlier", () => {
    // Its time counts before its start, as the clock was set back.
    const text = (phrase: ContinuedPhrase) =>
      `${phrase.before}${phrase.em}${phrase.middle}[${phrase.link}]${phrase.after}`;
    expect([
      "Part of Elden Ring from [Saturday night] counts here, as the clock was set back",
      "Elden Ring from [Saturday night] counts here in part, as the clock was set back",
    ]).toContain(text(continuedPhrase(late, "Elden Ring", sunday, { earlier: true })));
    expect(setBackLead(20 * MINUTE_MS)).toBe("The clock was set back, so 20m of it counted on ");
  });

  it("gives later parts with whole", () => {
    // It covers the part after midnight and the part on a later day.
    // Amounts never break across lines.
    const plain = (text: string) => text.replaceAll(" ", " ");
    expect(afterMidnightLead(135 * MINUTE_MS)).toBe("2h 15m of it after midnight, counted on ");
    expect(afterMidnightLead(20 * 1000)).toBe("Under a minute of it after midnight, counted on ");
    expect(plain(continuedAmounts(135 * MINUTE_MS, 215 * MINUTE_MS, false))).toBe(
      "2h 15m of its 3h 35m count on this day.",
    );
    expect(plain(continuedAmounts(20 * MINUTE_MS, 70 * MINUTE_MS, true))).toBe(
      "20m of its 1h 10m so far count on this day.",
    );
  });
});

describe("sessionTrustNote", () => {
  const flagged = session(at(2026, 9, 29, 21, 0), 60, { integrity_status: "suspicious" });

  it("explains a flag from its event", () => {
    const events = [event(flagged.id, "integrity_flagged", { reason: "wall_clock_step_mismatch" })];
    expect(sessionTrustNote(flagged, events)).toBe("The system clock jumped during it.");
  });

  it("falls back to a general reason", () => {
    expect(sessionTrustNote(flagged, [])).toBe("The clock jumped or the record was changed outside Vaultime.");
    const recovered = { ...flagged, integrity_status: "recovered" };
    expect(sessionTrustNote(recovered, [])).toBe("Rebuilt after an unclean exit.");
  });

  it("mentions skipped sleep", () => {
    // Flags of other sessions stay out.
    const played = session(at(2026, 9, 29, 21, 0), 60);
    const events = [
      event(played.id, "tracking_gap", { wall_gap_ms: 2 * HOUR_MS + 14 * MINUTE_MS }),
      event("someone-else", "integrity_flagged", { reason: "wall_clock_moved_backwards" }),
    ];
    expect(sessionTrustNote(played, events)).toBe("2h 14m of sleep or pause left out.");
    expect(sessionTrustNote(played, [])).toBeNull();
  });

  it("words phone clock set", () => {
    // It says how far the clock was set, ahead or back.
    const played = session(at(2026, 9, 29, 21, 0), 60);
    const set = (clock_set_ms: number) => [event(played.id, "started", { clock_set_ms })];
    expect(sessionTrustNote(played, set(24 * HOUR_MS))).toBe(
      "Goes on from the session before, after the phone's clock was set 1 day ahead.",
    );
    const back = [...set(-90 * MINUTE_MS), event(played.id, "tracking_gap", { wall_gap_ms: 4 * MINUTE_MS })];
    expect(sessionTrustNote(played, back)).toBe(
      "4m of sleep or pause left out. Goes on from the session before, after the phone's clock was set 1h 30m back.",
    );
    expect(sessionTrustNote(played, set(30 * SECOND_MS))).toBe(
      "Goes on from the session before, after the phone's clock was set 30s ahead.",
    );
    // A set the phone noted a few milliseconds off a whole day.
    expect(sessionTrustNote(played, set(-(2 * 24 * HOUR_MS - 400)))).toBe(
      "Goes on from the session before, after the phone's clock was set 2 days back.",
    );
    expect(sessionTrustNote(played, set(24 * HOUR_MS + 123))).toBe(
      "Goes on from the session before, after the phone's clock was set 1 day ahead.",
    );
    expect(sessionTrustNote(played, set(59_700))).toBe(
      "Goes on from the session before, after the phone's clock was set 1m ahead.",
    );
    expect(sessionTrustNote(played, [event(played.id, "started", {})])).toBeNull();
  });

  it("says phone times are guessed", () => {
    const played = session(at(2026, 9, 29, 21, 0), 60);
    const guessed = [event(played.id, "ended", { runtime_ms: HOUR_MS, clock_guessed: true })];
    expect(sessionTrustNote(played, guessed)).toBe(
      "The phone's clock may have been set while Vaultime could not follow it, so this play may show twice or at another time.",
    );
  });

  it("counts a pause without its step", () => {
    const played = session(at(2026, 9, 29, 21, 0), 60);
    const pause = { wall_gap_ms: 2 * HOUR_MS + 40_000, since_boot_gap_ms: 2 * HOUR_MS, clock_step_ms: 40_000 };
    const back = { wall_gap_ms: 30 * MINUTE_MS, clock_step_ms: -30 * MINUTE_MS };
    const events = [event(played.id, "tracking_gap", pause), event(played.id, "tracking_gap", back)];
    expect(sessionTrustNote(played, events)).toBe("3h 00m of sleep or pause left out.");
    // A change of the clock that keeps it Local says nothing here.
    expect(sessionTrustNote(played, [event(played.id, "clock_step", { step_ms: -3_000 })])).toBeNull();
  });

  it("explains an older clock flag", () => {
    const flag = event(flagged.id, "integrity_flagged", { reason: "wall_clock_moved_backwards", drift_ms: -2_000 });
    const small = [{ ...flag, earlier_clock: { moved_ms: -3_000, within_limit: true } }];
    expect(sessionTrustNote(flagged, small)).toBe(
      "The system clock was set 3s back during it. Vaultime now notes changes this small and keeps such sessions Local.",
    );
    const large = [{ ...flag, earlier_clock: { moved_ms: -1_800_000, within_limit: false } }];
    expect(sessionTrustNote(flagged, large)).toBe("The system clock was set 30m back during it.");
  });

  it("words a flagged clock change", () => {
    const set = [event(flagged.id, "integrity_flagged", { reason: "clock_set_back", offset_ms: -180_000 })];
    expect(sessionTrustNote(flagged, set)).toBe("The system clock was set 3m back in all during it.");
    const past = [event(flagged.id, "integrity_flagged", { reason: "clock_set_back", offset_ms: -120_400 })];
    expect(sessionTrustNote(flagged, past)).toBe("The system clock was set 2m 01s back in all during it.");
    const jumped = [event(flagged.id, "integrity_flagged", { reason: "monotonic_clock_jumped" })];
    expect(sessionTrustNote(flagged, jumped)).toBe("Vaultime's own clocks disagreed during it.");
  });

  it("gives correction and manual reasons", () => {
    const edited = session(at(2026, 9, 29, 21, 0), 30, { integrity_status: "edited" });
    const corrected = [
      event(edited.id, "corrected", { reason: "left it running", runtime_ms: 30 * MINUTE_MS, previous: { runtime_ms: 5 * HOUR_MS } }),
    ];
    expect(sessionTrustNote(edited, corrected)).toBe("Cut short by you from 5h 00m (“left it running”).");
    const discarded = [
      event(edited.id, "corrected", { reason: "Only the launcher!", runtime_ms: 0, previous: { runtime_ms: HOUR_MS } }),
    ];
    expect(sessionTrustNote(edited, discarded)).toBe("All 1h 00m taken out by you (“Only the launcher!”).");
    const manual = session(at(2026, 9, 29, 21, 0), 30, { integrity_status: "manual" });
    expect(sessionTrustNote(manual, [event(manual.id, "added_manually", { reason: "On the Steam Deck" })])).toBe(
      "Added by you (“On the Steam Deck”).",
    );
    expect(sessionTrustNote(manual, [event(manual.id, "added_manually", { reason: "" })])).toBe("Added by you.");
    // A short reason never reads like part of a time.
    const short = [event(edited.id, "corrected", { reason: "123", runtime_ms: HOUR_MS, previous: { runtime_ms: 2 * HOUR_MS } })];
    expect(sessionTrustNote(edited, short)).toBe("Cut short by you from 2h 00m (“123”).");
  });
});

describe("copiesNote", () => {
  const names: Record<string, string> = { "pixel-old": "Pixel 9", "pixel-new": "Pixel 9", tablet: "Tablet" };
  const nameOf = (deviceId: string) => (deviceId === "desktop" ? null : (names[deviceId] ?? deviceId));
  const read = (device: string) => session(at(2026, 11, 2, 18), 50, { device_id: device });
  const counting = read("pixel-new");

  it("names other reads of play", () => {
    expect(copiesNote(counting, [], nameOf)).toBeNull();
    expect(copiesNote(counting, [read("tablet")], nameOf)).toBe("Also read on Tablet, counted once.");
    expect(copiesNote(counting, [read("pixel-old"), read("tablet"), read("tablet")], nameOf)).toBe(
      "Also read by another install on Pixel 9 and on Tablet, counted once.",
    );
    expect(copiesNote(counting, [read("desktop")], nameOf)).toBe("Also read on this PC, counted once.");
  });

  it("says a restore read it again", () => {
    expect(copiesNote(counting, [read("pixel-new")], nameOf)).toBe("Read again after a restore, counted once.");
    expect(copiesNote(counting, [read("pixel-new"), read("tablet")], nameOf)).toBe(
      "Also read on Tablet and again after a restore, counted once.",
    );
  });

  it("tells corrections from reads", () => {
    const copy = (id: string, device: string) => ({ ...read(device), id });
    const [first, again, tablet] = [copy("first", "pixel-new"), copy("again", "pixel-new"), copy("tablet", "tablet")];
    // The line is the copy a correction wrote of the first read.
    const corrected = { [counting.id]: first.id };
    expect(copiesNote(counting, [first], nameOf, corrected)).toBe("Corrected from the first read of this play, counted once.");
    expect(copiesNote(counting, [first, tablet, again], nameOf, corrected)).toBe(
      "Corrected from the first read of this play, also read on Tablet and again after a restore, counted once.",
    );
    expect(copiesNote(counting, [first, again], nameOf, corrected)).toBe(
      "Corrected from the first read of this play, also read again after a restore, counted once.",
    );
    // A correction folded into the line of the read it corrects.
    const correction = { [again.id]: counting.id };
    expect(copiesNote(counting, [again], nameOf, correction)).toBe(
      "Its correction does not count here, so this line shows the play as first read.",
    );
    expect(copiesNote(counting, [again, tablet], nameOf, correction)).toBe(
      "Also read on Tablet, counted once. Its correction does not count here, so this line shows the play as first read.",
    );
    // Another correction of the first read, which a merge brought back after a restore.
    expect(copiesNote(counting, [first, again], nameOf, { ...corrected, [again.id]: first.id })).toBe(
      "Corrected from the first read of this play, counted once.",
    );
  });
});

describe("countedWithCopyNote", () => {
  const nameOf = (deviceId: string) => (deviceId === "desktop" ? null : deviceId === "pixel" ? "Pixel 9" : "Laptop");
  const reads = (deviceId: string) => deviceId === "pixel";
  const shared = (overlapMs: number, device?: string) =>
    session(at(2026, 11, 2, 18), 50, { device_id: "laptop", copy_overlap_ms: overlapMs, copy_overlap_device: device });

  it("names the device holding it", () => {
    expect(countedWithCopyNote(shared(20 * MINUTE_MS, "pixel"), nameOf, reads)).toBe("20m counted with the copy read on Pixel 9.");
    expect(countedWithCopyNote(shared(20 * MINUTE_MS, "desktop"), nameOf, reads)).toBe(
      "20m counted with the copy played on this PC.",
    );
    expect(countedWithCopyNote(shared(20 * MINUTE_MS), nameOf, reads)).toBe("20m counted with another copy.");
  });

  it("says under a minute", () => {
    expect(countedWithCopyNote(shared(30 * SECOND_MS, "pixel"), nameOf, reads)).toBe(
      "Under a minute counted with the copy read on Pixel 9.",
    );
    expect(countedWithCopyNote(shared(0), nameOf, reads)).toBeNull();
  });
});
