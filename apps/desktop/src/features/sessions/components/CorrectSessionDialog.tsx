// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState, type FormEvent } from "react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import {
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
} from "@/components/ui/dialog";
import { Field } from "@/components/ui/field";
import { Input } from "@/components/ui/input";
import { MINUTE_MS, SESSION_NOTE_MAX_CHARS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import {
  formatClockTime,
  formatDate,
  formatHoursMinutes,
  fromLocalInput,
  parseVaultimeDate,
  toLocalInput,
} from "@/lib/time";
import type { Session } from "@/lib/types";
import { cn, describeError } from "@/lib/utils";

type Mode = "trim" | "discard";

/**
 * Corrects a finished session: counts it only up to a time, or takes all its
 * time out. A correction only ever takes time out, the core refuses anything
 * else. The session keeps its old times and the reason in its history.
 */
export function CorrectSessionDialog({
  session,
  gameTitle,
  copyNote,
  open,
  onOpenChange,
  onCorrected,
}: {
  session: Session;
  gameTitle?: string;
  /** Says which copy of a phone's play it corrects, where the line shows another one. */
  copyNote?: string;
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCorrected: () => void;
}) {
  const start = parseVaultimeDate(session.started_at_wall);
  const end = session.ended_at_wall ? parseVaultimeDate(session.ended_at_wall) : start;
  const [mode, setMode] = useState<Mode>("trim");
  const [endInput, setEndInput] = useState(toLocalInput(end));
  const [reason, setReason] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // Where a new end may lie, from the core: the stretches the session's clock
  // showed, which after a step of the clock reach past its start and end.
  // Its own end is always one. The field picks whole minutes, so a stretch
  // offers its first whole minute, and one without a whole minute none.
  const [shown, setShown] = useState<{ from: Date; to: Date }[] | null>(null);
  const stretches = (shown ?? [{ from: start, to: end }])
    .map(({ from, to }) => ({
      from: new Date(Math.ceil(from.getTime() / MINUTE_MS) * MINUTE_MS),
      to,
    }))
    .filter(({ from, to }) => from <= to);
  const earliest = stretches.at(0)?.from;
  const latest = stretches.at(-1)?.to;

  // The field drops seconds, so an untouched field keeps the exact end.
  const newEnd = endInput === toLocalInput(end) ? end : fromLocalInput(endInput);
  const endValid =
    mode === "discard" ||
    (newEnd !== null && (newEnd === end || stretches.some(({ from, to }) => newEnd >= from && newEnd <= to)));
  const endIso = mode === "trim" && endValid && newEnd ? newEnd.toISOString() : null;
  // The core works out what a cut keeps, from the session's own record, so
  // the preview is exactly what saving does.
  const [preview, setPreview] = useState<{ end: string; runtime_ms: number; active_ms: number } | null>(null);
  const [previewError, setPreviewError] = useState<{ end: string; message: string } | null>(null);
  useEffect(() => {
    if (!open || !endIso) return;
    let cancelled = false;
    api
      .previewTrim(session.id, endIso)
      .then((kept) => {
        if (cancelled) return;
        setPreview({ end: endIso, ...kept });
        setShown(kept.shown.map(({ from, to }) => ({ from: parseVaultimeDate(from), to: parseVaultimeDate(to) })));
      })
      .catch((previewFailure: unknown) => {
        if (!cancelled) setPreviewError({ end: endIso, message: describeError(previewFailure) });
      });
    return () => {
      cancelled = true;
    };
  }, [open, endIso, session.id]);
  // A correction works on the session's record, with time it set aside
  // for other games and time it counts with another copy.
  const aside = session.set_aside_ms;
  const shared = session.copy_overlap_ms;
  const recorded = session.record_runtime_ms;
  const kept = mode === "discard" ? { runtime_ms: 0, active_ms: 0 } : preview?.end === endIso ? preview : null;
  const previewFailed = mode === "trim" && !kept && previewError?.end === endIso ? previewError.message : null;
  const counts = kept?.runtime_ms ?? recorded;
  const activeAfter = kept?.active_ms ?? session.record_active_ms;
  const day = (date: Date) => formatDate(date, { weekday: "long", day: "numeric", month: "long" });
  const sameDay = day(start) === day(end);
  // "18:00 to 18:10 or 18:40 to 18:50", with the days where they differ.
  const oneDay = stretches.every(({ from, to }) => day(from) === day(start) && day(to) === day(start));
  const moment = (date: Date) => (oneDay ? formatClockTime(date) : `${day(date)}, ${formatClockTime(date)}`);
  const hint =
    stretches.length === 0
      ? "Its clock was set back past its start, so only taking out all its time works."
      : `Any time from ${stretches.map(({ from, to }) => `${moment(from)} to ${moment(to)}`).join(" or from ")}.`;

  async function save(event: FormEvent) {
    event.preventDefault();
    setSaving(true);
    setError(null);
    try {
      if (mode === "discard") {
        await api.discardSession(session.id, reason);
      } else if (newEnd) {
        await api.trimSession(session.id, newEnd.toISOString(), reason);
      }
      onCorrected();
      onOpenChange(false);
    } catch (saveError) {
      setError(describeError(saveError));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Dialog open={open} onOpenChange={onOpenChange}>
      <DialogContent className="sm:max-w-lg">
        <form className="grid gap-5" onSubmit={(event) => void save(event)}>
          <DialogHeader>
            <DialogTitle>Correct this session</DialogTitle>
            <DialogDescription>
              {gameTitle ? `${gameTitle}. ` : ""}
              {copyNote ? `${copyNote} ` : ""}A correction only takes time out, it never adds any. The old times
              and your reason stay in its history
              {session.integrity_status === "suspicious"
                ? ", and it stays labeled Suspicious."
                : session.integrity_status === "manual"
                  ? ", and it stays labeled Manual."
                  : ", and it is labeled Edited."}
            </DialogDescription>
          </DialogHeader>

          <dl className="grid grid-cols-[max-content_minmax(0,1fr)] gap-x-6 gap-y-2 border-y border-rule py-3.5 text-sm">
            <dt className="text-faint">Started</dt>
            <dd>
              {day(start)}, <span className="font-mono tabular-nums">{formatClockTime(start)}</span>
            </dd>
            <dt className="text-faint">Ended</dt>
            <dd>
              {sameDay ? "" : `${day(end)}, `}
              <span className="font-mono tabular-nums">{formatClockTime(end)}</span>
            </dd>
            <dt className="text-faint">Recorded</dt>
            <dd className="tabular-nums">
              {formatHoursMinutes(session.record_runtime_ms)}, {formatHoursMinutes(session.record_active_ms)} active
              {aside >= MINUTE_MS && `, ${formatHoursMinutes(aside)} set aside`}
            </dd>
          </dl>

          <div role="radiogroup" aria-label="How to correct it" className="grid gap-2">
            {(
              [
                ["trim", "Count it only until a time", "For a game left running after you stopped playing."],
                ["discard", "Take out all its time", "For a session that was no play at all."],
              ] as const
            ).map(([value, label, hint]) => (
              <label
                key={value}
                className={cn(
                  "flex cursor-pointer items-start gap-3 rounded-lg border px-3.5 py-3",
                  mode === value ? "border-accent/60 bg-raised" : "border-hairline",
                )}
              >
                <input
                  type="radio"
                  name="mode"
                  value={value}
                  checked={mode === value}
                  onChange={() => setMode(value)}
                  className="mt-1 accent-accent"
                />
                <span>
                  <span className="block text-sm text-text">{label}</span>
                  <span className="block text-ui text-faint">{hint}</span>
                </span>
              </label>
            ))}
          </div>

          {mode === "trim" && (
            <Field
              id="correct-end"
              label="Stopped playing at"
              hint={hint}
            >
              <Input
                id="correct-end"
                type="datetime-local"
                value={endInput}
                min={earliest && toLocalInput(earliest)}
                max={latest && toLocalInput(latest)}
                disabled={stretches.length === 0}
                onChange={(event) => setEndInput(event.target.value)}
              />
            </Field>
          )}

          <Field id="correct-reason" label="Why">
            <Input
              id="correct-reason"
              value={reason}
              maxLength={SESSION_NOTE_MAX_CHARS}
              placeholder={mode === "trim" ? "Left the game running overnight" : "Only the launcher was open"}
              onChange={(event) => setReason(event.target.value)}
            />
          </Field>

          <p className="text-sm text-soft">
            {previewFailed
              ? `What it would leave could not be worked out. ${previewFailed}`
              : counts === recorded
              ? "Nothing changes yet."
              : aside >= MINUTE_MS || shared >= MINUTE_MS
                ? // The line quotes what counts, so the record is named as such.
                  [
                    `Keeps ${formatHoursMinutes(counts)} of its ${formatHoursMinutes(recorded)} on record.`,
                    aside >= MINUTE_MS && "Time beside other games stays set aside.",
                    shared >= MINUTE_MS && "Time another copy of its play holds counts there once.",
                  ]
                    .filter(Boolean)
                    .join(" ")
                : `Counts ${formatHoursMinutes(counts)} instead of ${formatHoursMinutes(recorded)}, ${formatHoursMinutes(activeAfter)} of it active.`}
          </p>

          {error && <Notice tone="warning">{error}</Notice>}

          <DialogFooter>
            <Button type="button" variant="ghost" onClick={() => onOpenChange(false)}>
              Cancel
            </Button>
            <Button
              type="submit"
              disabled={saving || !reason.trim() || !endValid || counts === recorded}
            >
              {saving ? "Saving" : "Correct"}
            </Button>
          </DialogFooter>
        </form>
      </DialogContent>
    </Dialog>
  );
}
