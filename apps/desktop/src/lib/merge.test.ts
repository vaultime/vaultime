// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { at } from "@/test/sessions";
import type { MergePreview } from "@/lib/types";
import { backupHint, mergeChangesSomething, mergeDone, mergeHeadline, mergeNotes } from "./merge";

const preview: MergePreview = {
  backup_path: "C:/backups/laptop",
  backup_created_at: at(2026, 10, 3, 12),
  device_id: "laptop-id",
  device_name: "Laptop",
  new_sessions: 312,
  copies_here: 0,
  grown_sessions: 0,
  already_here: 0,
  newer_here: 0,
  removed_here: 0,
  running_there: 0,
  failing: 0,
  unknown_keys: false,
  first_merge: false,
  vouched_now: 0,
  own_failing: 0,
  overlapping_manual: 0,
  conflicts: [],
  games: [],
};

describe("merge text", () => {
  it("says what comes in", () => {
    expect(mergeHeadline(preview)).toMatch(/^From Laptop's backup of .+ come 312 sessions that are not here yet\.$/);
    expect(mergeHeadline({ ...preview, grown_sessions: 1 })).toContain(
      "312 sessions that are not here yet and 1 session that went on there",
    );
    expect(mergeHeadline({ ...preview, new_sessions: 0 })).toMatch(/^Nothing new to merge from Laptop's backup/);
    expect(mergeHeadline({ ...preview, new_sessions: 0, copies_here: 2 })).toMatch(
      /come 2 copies of play here, which count once with it\.$/,
    );
    expect(mergeHeadline({ ...preview, copies_here: 1 })).toContain(
      "312 sessions that are not here yet and 1 copy of play here, which counts once with it",
    );
  });

  it("notes trust after empty merge", () => {
    // A first merge that brings no session still lets this PC trust the other.
    const nothingYet = { ...preview, new_sessions: 0, running_there: 1, first_merge: true, records_trust: true };
    expect(mergeChangesSomething(nothingYet)).toBe(true);
    expect(mergeHeadline(nothingYet)).toMatch(
      /^Nothing to merge from Laptop's backup of .+ yet, but merging it lets this .+ trust Laptop, so its newer backups come in by themselves\.$/,
    );
    expect(mergeNotes(nothingYet)).toEqual([
      expect.stringMatching(/^Vaultime has not seen Laptop before/),
      "1 session still ran there and comes with the next merge.",
    ]);
    // With no key to trust, it notes nothing.
    const noKey = { ...nothingYet, records_trust: undefined, unknown_keys: true };
    expect(mergeChangesSomething(noKey)).toBe(false);
    expect(mergeHeadline(noKey)).toMatch(/yet, so Laptop stays unmerged\. Merge a later backup/);
  });

  it("counts sessions vouched for now", () => {
    // These are sessions already here that pass their check only now.
    expect(mergeHeadline({ ...preview, new_sessions: 0, vouched_now: 2 })).toMatch(
      /^With Laptop's backup of .+, 2 sessions here pass their check now\.$/,
    );
    expect(mergeHeadline({ ...preview, vouched_now: 1 })).toMatch(
      /come 312 sessions that are not here yet\. 1 session here passes its check now\.$/,
    );
    expect(mergeChangesSomething({ ...preview, new_sessions: 0 })).toBe(false);
    expect(mergeChangesSomething({ ...preview, new_sessions: 0, copies_here: 1 })).toBe(true);
    expect(mergeChangesSomething({ ...preview, new_sessions: 0, vouched_now: 1 })).toBe(true);
  });

  it("notes kept and unvouched sessions", () => {
    // Each case that keeps a session or lets one in unvouched gets a note.
    expect(mergeNotes(preview)).toEqual([]);
    const notes = mergeNotes({
      ...preview,
      failing: 1,
      own_failing: 2,
      unknown_keys: true,
      first_merge: true,
      overlapping_manual: 2,
      running_there: 2,
      removed_here: 1,
      already_here: 3,
      conflicts: [
        { session_id: "a", game_title: "Hades", started_at_wall: at(2026, 10, 1, 18), reason: "changed_on_both" },
      ],
    });
    expect(notes).toEqual([
      "Vaultime has not seen Laptop before, so it takes its ledger at its word, as it does for any new PC.",
      "1 session does not pass its check here, so it comes in Suspicious.",
      "2 sessions this PC played before it was set up again fail their check there, so they stay out.",
      "Laptop signs with a key this PC does not trust for it, so that key vouches for nothing here unless you say so below.",
      "2 sessions you added by hand here overlap sessions that come in. Where they count as the same game, the active play your other PCs recorded counts and the time added by hand is set aside, and every session stays.",
      "1 session went on differently on both PCs and stays as here.",
      "2 sessions still ran there and come with the next merge.",
      "1 session you removed here stays away.",
      "3 sessions are here already.",
    ]);
  });

  it("notes copy of failing update", () => {
    // Sessions that went on there fail their check, so the copy here stays.
    const failing = (session_id: string) => ({
      session_id,
      game_title: "Hades",
      started_at_wall: at(2026, 10, 1, 18),
      reason: "update_fails_check" as const,
    });
    expect(mergeNotes({ ...preview, conflicts: [failing("a")] })).toEqual([
      "1 session went on there but fails its check, so the copy here stays.",
    ]);
    expect(mergeNotes({ ...preview, conflicts: [failing("a"), failing("b")] })).toEqual([
      "2 sessions went on there but fail their check, so the copies here stay.",
    ]);
  });

  it("says when backup comes in", () => {
    // The backup is another PC's newest, merged before or not.
    const pc = { backup_created_at: at(2026, 10, 3, 12), sessions_count: 12, merged_before: true, newer: true };
    expect(backupHint({ ...pc, merged_before: false })).toMatch(/12 sessions\. After the first merge, newer backups come in by themselves\.$/);
    expect(backupHint(pc)).toMatch(/It comes in by itself within the hour\.$/);
    expect(backupHint({ ...pc, newer: false })).toMatch(/Merged\.$/);
    const waits = { device_id: "laptop", name: "Laptop", backup_id: "b", sessions_added: 0, sessions_grown: 0 };
    expect(backupHint(pc, { ...waits, outcome: "failing" })).toMatch(/fail their check, so it waits for you\.$/);
    expect(backupHint(pc, { ...waits, outcome: "merged" })).toMatch(/within the hour\.$/);
  });

  it("says cloud counts registered keys", () => {
    // A first merge from the cloud counts only the keys the PC registered there.
    expect(mergeNotes({ ...preview, first_merge: true }, { fromCloud: true })).toEqual([
      "Vaultime has not seen Laptop before, so it takes its ledger at its word for the keys Laptop registered with the cloud.",
    ]);
    expect(mergeNotes({ ...preview, first_merge: true, unknown_keys: true }, { fromCloud: true })).toEqual([
      "Vaultime has not seen Laptop before, so it takes its ledger at its word for the keys Laptop registered with the cloud.",
      "Laptop signs with a key it never registered with the cloud, so that key vouches for nothing here unless you say so below.",
    ]);
    // A PC merged before with a new key reads as from a folder.
    expect(mergeNotes({ ...preview, unknown_keys: true }, { fromCloud: true })).toEqual([
      "Laptop signs with a key this PC does not trust for it, so that key vouches for nothing here unless you say so below.",
    ]);
  });

  it("notes keys known through others", () => {
    // The PC is known only through others, so its registered keys count.
    expect(mergeNotes({ ...preview, known_through_others: true }, { fromCloud: true })).toEqual([
      "Vaultime knew Laptop only from the backups of other PCs, so it takes its ledger at its word for the keys Laptop registered with the cloud.",
    ]);
    expect(mergeNotes({ ...preview, new_sessions: 0, known_through_others: true })).toEqual([]);
  });

  it("offers merge that trusts key", () => {
    // The merge brings nothing but a new key the player vouched for.
    const vouching = { ...preview, new_sessions: 0, vouches_keys: true };
    expect(mergeChangesSomething(vouching)).toBe(true);
    expect(mergeHeadline(vouching)).toMatch(/but merging it lets this PC trust Laptop's new key/);
    const summary = {
      device_id: "laptop",
      device_name: "Laptop",
      sessions_added: 0,
      sessions_grown: 0,
      sessions_vouched: 0,
      failing: 0,
      games_added: 0,
      games_linked: 0,
      safety_backup_path: null,
      trusted_new_keys: true,
    };
    expect(mergeDone(summary)).toBe("This PC trusts Laptop now, so its newer backups come in by themselves.");
  });

  it("says what a merge did", () => {
    const summary = {
      device_id: "laptop-id",
      device_name: "Laptop",
      sessions_added: 2,
      sessions_grown: 1,
      sessions_vouched: 0,
      failing: 0,
      games_added: 1,
      games_linked: 1,
      safety_backup_path: null,
    };
    expect(mergeDone(summary)).toBe("Merged 3 sessions from Laptop.");
    expect(mergeDone({ ...summary, sessions_added: 0, sessions_grown: 0 })).toBe("Nothing new came from Laptop.");
    expect(mergeDone({ ...summary, sessions_vouched: 2 })).toBe(
      "Merged 3 sessions from Laptop. This PC vouches for 2 more sessions of Laptop now.",
    );
    expect(mergeDone({ ...summary, sessions_added: 0, sessions_grown: 0, sessions_vouched: 1 })).toBe(
      "This PC vouches for 1 more session of Laptop now.",
    );
  });
});
