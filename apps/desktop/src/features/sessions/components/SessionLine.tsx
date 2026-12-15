// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useMemo, useRef, useState, type FormEvent, type ReactNode } from "react";
import { flushSync } from "react-dom";
import { Award, NotebookPen, Scissors } from "lucide-react";
import { EntryRow } from "@/components/layout/EntryRow";
import { PhraseText } from "@/components/media/PhraseText";
import { IntegrityBadge } from "@/components/status/IntegrityBadge";
import { Button } from "@/components/ui/button";
import { Input } from "@/components/ui/input";
import { useLibrary, useRunningSession } from "@/features/library/library-context";
import { CorrectSessionDialog } from "@/features/sessions/components/CorrectSessionDialog";
import { MINUTE_MS, SESSION_NOTE_MAX_CHARS, USAGE_JOIN_GAP_MS } from "@/lib/constants";
import { isMergedPc, pcName, recordedElsewhere } from "@/lib/devices";
import { recordedThrough } from "@/lib/links";
import {
  copiesNote,
  countedWithCopyNote,
  describeSession,
  sessionAmounts,
  sessionTrustNote,
  setAsideNote,
} from "@/lib/session-lines";
import { formatClockTime, formatSessionStart, parseVaultimeDate } from "@/lib/time";
import type { OwnCopy, PlayBefore, Session, SessionEvent } from "@/lib/types";
import { DEVICE } from "@/lib/platform";
import { cn, describeError } from "@/lib/utils";

/**
 * What a session a phone's usage read holds open says after its numbers: up
 * to when it counts, and who adds its end, or for one left open for good,
 * that later play counts on its own. `elsewhere` names the phone that
 * recorded it, null on that phone itself.
 */
function heldLine(session: Session, elsewhere: string | null): string | null {
  if (!(session.held_on || session.left_open_on) || !session.ended_at_wall) return null;
  const until = formatClockTime(parseVaultimeDate(session.ended_at_wall));
  if (session.left_open_on) {
    const later = "later play counts as a session of its own.";
    if (!elsewhere) return `Counted up to ${until}. A restore brought it back open, so ${later}`;
    return session.left_by_a_restore
      ? `Played on ${elsewhere} up to ${until}. A restore brought it back open there, so ${later}`
      : `Played on ${elsewhere} up to ${until}. Later play counts as a session of its own.`;
  }
  const gap = USAGE_JOIN_GAP_MS / MINUTE_MS;
  if (!elsewhere) {
    return `Counted up to ${until}. Vaultime adds the end once ${gap} minutes pass without the game.`;
  }
  return `Played on ${elsewhere} up to ${until}. The phone adds the end with its next sync or backup after ${gap} minutes without the game.`;
}

/**
 * Which copy a line of another device's copy corrects: the one this device
 * read, which counts first once corrected where the core says so.
 */
function ownCopyNote(copy: Session, countsFirst: boolean): string {
  const from = formatClockTime(parseVaultimeDate(copy.started_at_wall));
  return `It corrects the copy this ${DEVICE} read, from ${from}${countsFirst ? ", which then counts first" : ""}.`;
}

/** What a correction of a session left open for good on this device writes, as the core keeps that session as it is. */
const LEFT_OPEN_NOTE = "It stays open as it is, so the correction goes into a copy of its play that counts in its place.";

/** One session as a sentence, with its numbers, a note of its own and the trust label. */
export function SessionLine({
  session: stored,
  events,
  gameTitle,
  titleColor,
  titleFill,
  before,
  when,
  cover,
  highlighted = false,
  record,
  pictures,
  amountsNote,
  copies = [],
  ownCopy,
  corrections,
  bordered = true,
  note,
  copyNotes = [],
  onSaveNote,
  onCorrected,
}: {
  session: Session;
  /** Events of this session or more, used to explain flags and skipped time. */
  events: SessionEvent[];
  /** Set when the list mixes games. */
  gameTitle?: string;
  /** Color of the title, matching the game's marks elsewhere on the page. */
  titleColor?: string;
  /** A blend painted into the title, for a game shown in two colors. */
  titleFill?: string;
  /**
   * What the game's play before it holds, as the core read it with the
   * session, so the line can tell a first session, a return or a record.
   */
  before?: PlayBefore;
  /** Replaces the start day and time in the left column. */
  when?: string;
  /** The game's cover beside the sentence, for a list that mixes games. */
  cover?: ReactNode;
  /** Marks the line, its time in the title color, while another part of the page points at it. */
  highlighted?: boolean;
  /** A record the session holds, said under its numbers. */
  record?: string;
  /** Pictures from the session, under its numbers. */
  pictures?: ReactNode;
  /** Said after the amounts, like how much of the session counts on a later day. */
  amountsNote?: ReactNode;
  /** Copies of its play, read elsewhere or again, that count nothing and fold into this line. */
  copies?: Session[];
  /** The copy among `copies` this device read that covers all the line shows, as the core finds it. */
  ownCopy?: OwnCopy;
  /** Of this line and `copies`, each a correction wrote of another of them, with the session it corrects, as the core finds it. */
  corrections?: Record<string, string>;
  bordered?: boolean;
  note?: string;
  /** Notes on `copies`, which show under its own and are changed nowhere, as the copies have no line. */
  copyNotes?: string[];
  /** Lets the player write a note. An empty note removes it. */
  onSaveNote?: (note: string) => Promise<void>;
  /** Lets the player correct a finished session, then reloads. */
  onCorrected?: () => void;
}) {
  // A running session takes its times from the last poll, the stored list
  // only reloads when one starts or ends.
  const session = useRunningSession(stored.id) ?? stored;
  const trustNote = sessionTrustNote(session, events);
  // The game's history can be long, and a running session's line draws
  // again with every poll.
  const line = useMemo(
    () => describeSession(session, { gameTitle, before }),
    [session, gameTitle, before],
  );
  const live = !session.ended_at_wall;
  const { devices, thisDeviceId, links, unchecked } = useLibrary();
  const elsewhere = recordedElsewhere(session, devices, thisDeviceId);
  const through = recordedThrough(session, links, thisDeviceId);
  // Only the PC that recorded a merged session may change its history.
  const merged = isMergedPc(devices, session.device_id);
  // The core corrects a session left open for good only on the device that
  // recorded it, by a copy of its play, and one still held once it ends.
  const correctable = (shown: Session) =>
    Boolean(onCorrected) &&
    Boolean(shown.ended_at_wall) &&
    (shown.device_id === thisDeviceId || !isMergedPc(devices, shown.device_id)) &&
    !shown.still_running_on &&
    !shown.held_on &&
    (!shown.left_open_on || shown.device_id === thisDeviceId);
  // The line of another device's copy corrects this device's own copy of
  // the play folded into it, where the core found that copy covers all the
  // line shows, so the correction reaches all of it.
  const own = ownCopy && copies.find((copy) => copy.id === ownCopy.session_id);
  const corrects = correctable(session) ? session : own && correctable(own) ? own : undefined;
  const held = heldLine(session, elsewhere);
  const nameOf = (deviceId: string) => (deviceId === thisDeviceId ? null : pcName(devices, deviceId));
  const copied = copiesNote(session, copies, nameOf, corrections);
  const countedWithCopy = countedWithCopyNote(session, nameOf, (deviceId) =>
    devices.some((device) => device.id === deviceId && device.platform === "android"),
  );
  const setAside = setAsideNote(session);
  const [editing, setEditing] = useState(false);
  const noteButton = useRef<HTMLButtonElement>(null);
  const [draft, setDraft] = useState("");
  const [saving, setSaving] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [correcting, setCorrecting] = useState(false);

  function startEditing() {
    setDraft(note ?? "");
    setError(null);
    setEditing(true);
  }

  /** Closes the note editor, with the focus back on the button that opened it. */
  function closeEditor() {
    flushSync(() => setEditing(false));
    noteButton.current?.focus();
  }

  async function save(event: FormEvent) {
    event.preventDefault();
    if (!onSaveNote) return;
    setSaving(true);
    try {
      await onSaveNote(draft);
      closeEditor();
    } catch (saveError) {
      setError(describeError(saveError));
    } finally {
      setSaving(false);
    }
  }

  return (
    <EntryRow
      className={cn("group", bordered && "border-b border-rule py-3.5")}
      when={when ?? formatSessionStart(session.started_at_wall)}
      whenStyle={highlighted ? { color: titleColor ?? "var(--text)" } : undefined}
      lead={cover}
      aside={
        <>
          <IntegrityBadge status={session.integrity_status} checking={unchecked.has(session.id)} />
          {!editing && (onSaveNote || corrects) && (
            // Shown on pointing, or always where nothing points, as on a touch screen.
            <span className="flex opacity-0 transition-opacity group-hover:opacity-100 focus-within:opacity-100 pointer-coarse:opacity-100">
              {onSaveNote && (
                <Button
                  ref={noteButton}
                  variant="ghost"
                  size="icon-sm"
                  aria-label={note ? "Edit the note" : "Add a note"}
                  title={note ? "Edit the note" : "Add a note"}
                  onClick={startEditing}
                  className="text-faint pointer-coarse:size-12"
                >
                  <NotebookPen className="size-3.5" />
                </Button>
              )}
              {corrects && (
                <Button
                  variant="ghost"
                  size="icon-sm"
                  aria-label="Correct the time"
                  title="Correct the time"
                  onClick={() => setCorrecting(true)}
                  className="text-faint pointer-coarse:size-12"
                >
                  <Scissors className="size-3.5" />
                </Button>
              )}
            </span>
          )}
        </>
      }
    >
      <div className={cn("font-prose text-story leading-snug text-pretty", live && "text-accent")}>
        <PhraseText phrase={line} emColor={titleColor} emFill={titleFill} />
      </div>
      <div className="mt-1 text-ui text-faint">
        {sessionAmounts(session)}
        {live ? " so far." : "."}
        {amountsNote && <span> {amountsNote}</span>}
        {countedWithCopy && <span> {countedWithCopy}</span>}
        {setAside && <span> {setAside}</span>}
        {elsewhere && !held && (
          <span>
            {" "}
            Played on {elsewhere}.{merged && !corrects && ` Only ${elsewhere} can correct it.`}
          </span>
        )}
        {held && <span> {held}</span>}
        {copied && <span> {copied}</span>}
        {through && <span> Played through {through}.</span>}
        {session.still_running_on && (
          <span>
            {" "}
            Still running on {session.still_running_on} when the backup was made, so it counts up to then. A later
            merge brings the rest.
          </span>
        )}
        {trustNote && <span className="text-soft"> {trustNote}</span>}
      </div>
      {record && (
        <p className="mt-1.5 flex items-center gap-1.5 text-xs text-soft">
          <Award className="size-3.5 shrink-0" style={{ color: titleColor }} aria-hidden="true" />
          {record}
        </p>
      )}
      {editing ? (
        <form className="mt-2.5 flex flex-wrap items-center gap-2" onSubmit={(event) => void save(event)}>
          <Input
            value={draft}
            onChange={(event) => setDraft(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === "Escape") closeEditor();
            }}
            maxLength={SESSION_NOTE_MAX_CHARS}
            placeholder="A line about this session"
            aria-label="Note on this session"
            // eslint-disable-next-line jsx-a11y-x/no-autofocus -- the player just opened the field to write in it
            autoFocus
            className="h-9 max-w-[480px] min-w-0 flex-1"
          />
          <Button type="submit" size="sm" disabled={saving}>
            Save
          </Button>
          <Button type="button" variant="ghost" size="sm" onClick={closeEditor}>
            Cancel
          </Button>
          {error && <p className="w-full text-ui text-amber [overflow-wrap:anywhere]">{error}</p>}
        </form>
      ) : (
        note && <p className="font-prose mt-1.5 text-lead leading-snug text-soft italic">“{note}”</p>
      )}
      {copyNotes
        .filter((text) => text !== note)
        .map((text) => (
          <p key={text} className="font-prose mt-1.5 text-lead leading-snug text-soft italic">
            “{text}”
          </p>
        ))}
      {pictures}
      {onCorrected && correcting && corrects && (
        <CorrectSessionDialog
          session={corrects}
          gameTitle={gameTitle}
          copyNote={
            corrects !== session
              ? ownCopyNote(corrects, ownCopy?.counts_first ?? false)
              : session.left_open_on
                ? LEFT_OPEN_NOTE
                : undefined
          }
          open={correcting}
          onOpenChange={setCorrecting}
          onCorrected={onCorrected}
        />
      )}
    </EntryRow>
  );
}
