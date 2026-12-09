// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { formatLongDate } from "@/lib/time";
import type { AutoMerge, CloudPc, MergePreview, MergeSummary } from "@/lib/types";
import { capitalize, plural } from "@/lib/words";
import { ANY_DEVICE, DEVICE } from "@/lib/platform";

/** Why an automatic merge left a PC's newest backup for the player. */
const WAITING: Record<Exclude<AutoMerge["outcome"], "merged">, string> = {
  new_key: `Its newest backup brings a key this ${DEVICE} does not know yet, so it waits for you.`,
  failing: "Its newest backup has sessions that fail their check, so it waits for you.",
  error: "Its newest backup did not come in by itself yet. If that lasts, merge it to see why.",
};

/** What the row of another PC's newest backup, in the cloud or the sync folder, says about it. */
export function backupHint(
  pc: Pick<CloudPc, "backup_created_at" | "sessions_count" | "merged_before" | "newer">,
  waiting?: AutoMerge,
): string {
  const backup = `Backup of ${formatLongDate(pc.backup_created_at)}, ${plural(pc.sessions_count, "session")}.`;
  if (waiting && waiting.outcome !== "merged") return `${backup} ${WAITING[waiting.outcome]}`;
  if (!pc.merged_before) return `${backup} After the first merge, newer backups come in by themselves.`;
  if (pc.newer) return `${backup} It comes in by itself within the hour.`;
  return `${backup} Merged.`;
}

/** The PC a backup comes from, by the name it gave itself. */
export function sourceName(preview: Pick<MergePreview, "device_name" | "device_id">): string {
  return preview.device_name ?? preview.device_id;
}

/** Whether a merge would change anything. */
export function mergeChangesSomething(preview: MergePreview): boolean {
  return (
    preview.new_sessions + preview.copies_here + preview.grown_sessions + preview.vouched_now > 0 ||
    Boolean(preview.vouches_keys) ||
    Boolean(preview.records_trust)
  );
}

/** What a merge brings in, in a sentence or two. */
export function mergeHeadline(preview: MergePreview): string {
  const from = sourceName(preview);
  const when = formatLongDate(preview.backup_created_at);
  const parts = [];
  if (preview.new_sessions > 0) parts.push(`${plural(preview.new_sessions, "session")} that are not here yet`);
  if (preview.copies_here > 0) {
    const one = preview.copies_here === 1;
    parts.push(`${preview.copies_here} ${one ? "copy" : "copies"} of play here, which ${one ? "counts" : "count"} once with it`);
  }
  if (preview.grown_sessions > 0) {
    parts.push(`${plural(preview.grown_sessions, "session")} that went on there`);
  }
  const vouched =
    preview.vouched_now > 0
      ? `${plural(preview.vouched_now, "session")} here ${preview.vouched_now === 1 ? "passes its" : "pass their"} check now`
      : null;
  if (parts.length === 0) {
    if (vouched) return `With ${from}'s backup of ${when}, ${vouched}.`;
    if (preview.vouches_keys) {
      return `Nothing new comes from ${from}'s backup of ${when}, but merging it lets this ${DEVICE} trust ${from}'s new key, so its newer backups come in by themselves again.`;
    }
    if (preview.records_trust) {
      return `Nothing to merge from ${from}'s backup of ${when} yet, but merging it lets this ${DEVICE} trust ${from}, so its newer backups come in by themselves.`;
    }
    // With no key to trust, a first merge that brings nothing notes nothing.
    return preview.first_merge
      ? `Nothing to merge from ${from}'s backup of ${when} yet, so ${from} stays unmerged. Merge a later backup that brings its play, and its newer backups follow by themselves.`
      : `Nothing new to merge from ${from}'s backup of ${when}.`;
  }
  const coming = `From ${from}'s backup of ${when} come ${parts.join(" and ")}.`;
  return vouched ? `${coming} ${capitalize(vouched)}.` : coming;
}

/** What stays as it is, and what comes in without this PC vouching for it. */
export function mergeNotes(preview: MergePreview, { fromCloud = false } = {}): string[] {
  const from = sourceName(preview);
  const notes = [];
  if (preview.first_merge && mergeChangesSomething(preview)) {
    notes.push(
      fromCloud
        ? `Vaultime has not seen ${from} before, so it takes its ledger at its word for the keys ${from} registered with the cloud.`
        : `Vaultime has not seen ${from} before, so it takes its ledger at its word, as it does for any new ${ANY_DEVICE}.`,
    );
  }
  if (preview.known_through_others && mergeChangesSomething(preview)) {
    notes.push(
      `Vaultime knew ${from} only from the backups of other ${ANY_DEVICE}s, so it takes its ledger at its word for the keys ${from} registered with the cloud.`,
    );
  }
  if (preview.failing > 0) {
    notes.push(
      `${plural(preview.failing, "session")} ${preview.failing === 1 ? "does" : "do"} not pass ${preview.failing === 1 ? "its" : "their"} check here, so ${preview.failing === 1 ? "it comes" : "they come"} in Suspicious.`,
    );
  }
  if (preview.own_failing > 0) {
    const one = preview.own_failing === 1;
    notes.push(
      `${plural(preview.own_failing, "session")} this ${DEVICE} played before it was set up again ${one ? "fails its" : "fail their"} check there, so ${one ? "it stays" : "they stay"} out.`,
    );
  }
  if (preview.unknown_keys) {
    notes.push(
      fromCloud && preview.first_merge
        ? `${from} signs with a key it never registered with the cloud, so that key vouches for nothing here unless you say so below.`
        : `${from} signs with a key this ${DEVICE} does not trust for it, so that key vouches for nothing here unless you say so below.`,
    );
  }
  if (preview.overlapping_manual > 0) {
    const one = preview.overlapping_manual === 1;
    notes.push(
      `${plural(preview.overlapping_manual, "session")} you added by hand here ${one ? "overlaps" : "overlap"} sessions that come in. Where they count as the same game, the active play your other ${ANY_DEVICE}s recorded counts and the time added by hand is set aside, and every session stays.`,
    );
  }
  const changed = preview.conflicts.filter((conflict) => conflict.reason === "changed_on_both").length;
  if (changed > 0) {
    notes.push(`${plural(changed, "session")} went on differently on both ${ANY_DEVICE}s and ${changed === 1 ? "stays" : "stay"} as here.`);
  }
  const failingUpdates = preview.conflicts.length - changed;
  if (failingUpdates > 0) {
    notes.push(
      failingUpdates === 1
        ? "1 session went on there but fails its check, so the copy here stays."
        : `${plural(failingUpdates, "session")} went on there but fail their check, so the copies here stay.`,
    );
  }
  if (preview.running_there > 0) {
    notes.push(`${plural(preview.running_there, "session")} still ran there and ${preview.running_there === 1 ? "comes" : "come"} with the next merge.`);
  }
  if (preview.removed_here > 0) {
    notes.push(`${plural(preview.removed_here, "session")} you removed here ${preview.removed_here === 1 ? "stays" : "stay"} away.`);
  }
  if (preview.already_here > 0) {
    notes.push(`${plural(preview.already_here, "session")} ${preview.already_here === 1 ? "is" : "are"} here already.`);
  }
  return notes;
}

/** What a merge did. */
export function mergeDone(summary: MergeSummary): string {
  const from = summary.device_name ?? summary.device_id;
  const sessions = summary.sessions_added + summary.sessions_grown;
  const vouched =
    summary.sessions_vouched > 0
      ? `This ${DEVICE} vouches for ${plural(summary.sessions_vouched, "more session")} of ${from} now.`
      : null;
  if (sessions === 0) {
    const trusted = summary.trusted_new_keys
      ? `This ${DEVICE} trusts ${from} now, so its newer backups come in by themselves.`
      : null;
    return vouched ?? trusted ?? `Nothing new came from ${from}.`;
  }
  const merged = `Merged ${plural(sessions, "session")} from ${from}.`;
  return vouched ? `${merged} ${vouched}` : merged;
}
