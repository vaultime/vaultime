// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Fragment, memo, useRef, useState, type CSSProperties, type ReactNode } from "react";
import { CARD_WIDTH_PX, cardPosition } from "@/components/charts/play-card";
import { usePointedAt } from "@/components/charts/pointed-at";
import { EntryRow } from "@/components/layout/EntryRow";
import { MarkRows } from "@/components/marks/MarkRows";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { GameStatusIcon } from "@/components/status/GameStatusIcon";
import { useRunningSession, type GameLook } from "@/features/library/library-context";
import { SessionLine } from "@/features/sessions/components/SessionLine";
import { DAYS_PER_WEEK } from "@/lib/constants";
import type { LineMark } from "@/lib/marks";
import { sideBySideSentence, statusSentence } from "@/lib/sentences";
import { afterMidnightLead, continuedAmounts, continuedPhrase, sessionAmounts, setBackLead } from "@/lib/session-lines";
import { foldedNotes } from "@/lib/sessions";
import {
  calendarDaysAgo,
  compareTimes,
  formatClockTime,
  formatDate,
  formatHoursMinutes,
  formatSpanOnDay,
  parseVaultimeDate,
  startOfDay,
  toDayKey,
} from "@/lib/time";
import type { DayShare, OwnCopy, PlayBefore, PlayRun, Session, SessionEvent, SessionScreenshots } from "@/lib/types";
import { cn } from "@/lib/utils";
import { PlayBlock } from "./PlayBlock";
import { ScreenshotStrip } from "./ScreenshotStrip";
import { BLEED_PX, HIT_SLOP_PX, hatch, OUTLINE_GAP_PX, placeOnDay, TICKS, type Place } from "./strip";
import { continuedOn, dayId, entryId, type JournalDay } from "./week";

/** A session's part on a day's strip, with whether it runs in from or out to midnight. */
interface StripPart {
  session: Session;
  place: Place;
  startMs: number;
  endMs: number;
  openStart: boolean;
  openEnd: boolean;
}

/** Local midnight at the start of the day a share is on. */
const dayOf = (share: DayShare) => parseVaultimeDate(share.day);

/**
 * What a session on the strip is, for the pointer: its game, when it ran,
 * and with play past midnight each day's part and the whole.
 */
export function SessionCard({
  session: stored,
  shares,
  day,
  title,
  mark,
  style,
}: {
  session: Session;
  shares: DayShare[];
  day: Date;
  title: string;
  mark: string;
  style: CSSProperties;
}) {
  const session = useRunningSession(stored.id) ?? stored;
  const started = parseVaultimeDate(session.started_at_wall);
  const ended = session.ended_at_wall ? parseVaultimeDate(session.ended_at_wall) : null;
  const dayName = (share: DayShare) =>
    formatDate(dayOf(share), shares.length > DAYS_PER_WEEK ? { day: "numeric", month: "short" } : { weekday: "long" });
  return (
    <div
      aria-hidden="true"
      data-layout-popup
      style={{ width: CARD_WIDTH_PX, ...style }}
      className="pointer-events-none absolute z-20 rounded-xl border border-hairline bg-surface px-4 py-3 shadow-lg shadow-scrim/40"
    >
      <div className="flex items-center gap-2.5 text-ui">
        <span className="size-2 shrink-0 rounded-full" style={{ background: mark }} />
        <span className="min-w-0 flex-1 truncate">{title}</span>
      </div>
      <div className="mt-1 font-mono text-xs text-faint">
        {formatSpanOnDay(started, ended, startOfDay(started))}
      </div>
      {shares.length > 1 ? (
        <>
          <ul className="mt-2.5 flex flex-col gap-1">
            {shares.map((share) => {
              const here = share.day === toDayKey(day);
              return (
                <li key={share.day} className={cn("flex items-baseline gap-2.5 text-ui", !here && "text-faint")}>
                  <span className="min-w-0 flex-1 truncate">{dayName(share)}</span>
                  <span className="shrink-0 text-xs tabular-nums">{formatHoursMinutes(share.runtime_ms)}</span>
                </li>
              );
            })}
          </ul>
          <div className="mt-2 flex items-baseline gap-2.5 border-t border-rule pt-2 text-ui text-soft">
            <span className="min-w-0 flex-1">{ended ? "In all" : "So far"}</span>
            <span className="shrink-0 text-xs tabular-nums">{formatHoursMinutes(session.counted_runtime_ms)}</span>
          </div>
        </>
      ) : (
        <div className="mt-1.5 text-xs text-soft">{sessionAmounts(session)}</div>
      )}
    </div>
  );
}

/** The part of a session on a day after its first, of all it counts so far while it runs. */
export function ContinuedAmounts({ share, stored }: { share: DayShare; stored: Session }) {
  const session = useRunningSession(stored.id) ?? stored;
  return <>{continuedAmounts(share.runtime_ms, session.counted_runtime_ms, !session.ended_at_wall)}</>;
}

/** A game's cover in the column between an entry's time and its sentence. */
function EntryCover({ summary, title }: { summary: GameLook | undefined; title: string }) {
  return (
    <Cover title={title} src={summary?.cover} variant="tile" className="aspect-[2/3] w-9 self-start text-row" />
  );
}

/** A link inside a sentence, to the other part of a session past midnight. */
function JumpLink({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={label}
      onClick={onClick}
      className="cursor-pointer rounded-[2px] underline decoration-hairline-strong decoration-1 underline-offset-[0.2em] transition-colors hover:decoration-current focus-visible:decoration-current focus-visible:outline-none focus-visible:ring-2 focus-visible:ring-accent/50"
    >
      {children}
    </button>
  );
}

/**
 * "Thursday", "Thursday and Saturday" or "Thursday to Sunday", each day a link
 * to that day, "to" only for days next to each other. A day a week or more
 * from `day`, the one the line is on, goes by its date.
 */
function DayLinks({ shares, day, onJump }: { shares: DayShare[]; day: Date; onJump: (day: Date) => void }) {
  const link = (share: DayShare) => {
    const far = Math.abs(calendarDaysAgo(dayOf(share), day)) >= DAYS_PER_WEEK;
    const name = formatDate(dayOf(share), far ? { day: "numeric", month: "long" } : { weekday: "long" });
    return (
      <JumpLink key={share.day} label={`${name}, where part of this session counts`} onClick={() => onJump(dayOf(share))}>
        {name}
      </JumpLink>
    );
  };
  // Runs of days next to each other, three or more read as one stretch.
  const runs: DayShare[][] = [];
  for (const share of shares) {
    const run = runs[runs.length - 1];
    const previous = run?.[run.length - 1];
    if (previous && calendarDaysAgo(dayOf(previous), dayOf(share)) === 1) run.push(share);
    else runs.push([share]);
  }
  const items: ReactNode[] = runs.flatMap((run) =>
    run.length > 2
      ? [
          <span key={run[0].day}>
            {link(run[0])} to {link(run[run.length - 1])}
          </span>,
        ]
      : run.map(link),
  );
  return (
    <>
      {items.map((item, index) => (
        <Fragment key={index}>
          {index === 0 ? "" : index === items.length - 1 ? " and " : ", "}
          {item}
        </Fragment>
      ))}
    </>
  );
}

/** One day of the journal: its strip of play and a sentence per session. */
export const DaySection = memo(function DaySection({
  day,
  byGame,
  beforeOf,
  sessionsById,
  sharesOf,
  copiesOf,
  ownCopyOf,
  corrections,
  markOf,
  fillOf,
  events,
  notes,
  onSaveNote,
  onCorrected,
  marksOf,
  screenshotsOf,
  onOpenScreenshot,
  flashed,
  linked,
  onLink,
  onJump,
}: {
  day: JournalDay;
  byGame: ReadonlyMap<string, GameLook>;
  /** What the play of a line's game held before it, as the core read it with the week. */
  beforeOf: (sessionId: string) => PlayBefore | undefined;
  sessionsById: Map<string, Session>;
  /** A session cut at midnight by its id, each day with the time it counts there. */
  sharesOf: (sessionId: string) => DayShare[];
  /** The copies of a session's play that fold into its line, see `JournalWeekPlay.copies`. */
  copiesOf: (sessionId: string) => Session[];
  /** The copy this device read that a line corrects, see `JournalWeekPlay.own_copies`. */
  ownCopyOf: (sessionId: string) => OwnCopy | undefined;
  /** Of a line and the copies folded into it, each a correction wrote of another of them, see `JournalWeekPlay.corrects`. */
  corrections?: Record<string, string>;
  /** The game's color in this week. */
  markOf: (gameId: string) => string;
  /** What a game's time bars are filled with. */
  fillOf: (gameId: string) => string;
  events: SessionEvent[];
  notes: Record<string, string>;
  onSaveNote: (sessionId: string, note: string) => Promise<void>;
  onCorrected: () => void;
  /** The marks a line shows under it, by its session and the day it shows on, see `lineMarks`. */
  marksOf: (sessionId: string, dayKey: string) => LineMark[];
  /** The Steam screenshots taken during a session. */
  screenshotsOf: (sessionId: string) => SessionScreenshots | undefined;
  onOpenScreenshot: (sessionId: string, index: number) => void;
  /** Whether a jump just went to this day, which marks its name. */
  flashed: boolean;
  /** The session marked on every day it ran. */
  linked: string | null;
  onLink: (sessionId: string | null) => void;
  /** Goes to a session's entry or line on a day, in another week too. */
  onJump: (sessionId: string, day: Date) => void;
}) {
  const frame = useRef<HTMLDivElement>(null);
  const [card, setCard] = useState<{ sessionId: string; style: CSSProperties } | null>(null);
  const pointed = usePointedAt();
  const dayKey = toDayKey(day.start);
  const titleOf = (gameId: string) => byGame.get(gameId)?.game.title ?? "a removed game";
  const fillFor = (gameId: string) => (fillOf(gameId) === markOf(gameId) ? undefined : fillOf(gameId));

  // Each session's parts on the strip as the core placed them, and whether
  // they run in from the day before or out past midnight.
  const parts: StripPart[] = day.parts.flatMap((part) => {
    const session = sessionsById.get(part.session_id);
    if (!session) return [];
    return [
      {
        session,
        place: placeOnDay(new Date(part.start_ms), new Date(part.end_ms), day.start),
        startMs: part.start_ms,
        endMs: part.end_ms,
        openStart: part.open_start,
        openEnd: part.open_end,
      },
    ];
  });
  const runOpenStart = (run: PlayRun) => parts.some((part) => part.openStart && part.startMs === run.start_ms);
  const runOpenEnd = (run: PlayRun) => parts.some((part) => part.openEnd && part.endMs === run.end_ms);

  // Sessions that began on an earlier day get a quiet line that leads back
  // to their entry, one per session however many parts it has here.
  const continued = continuedOn(day, sessionsById, sharesOf);

  /** Pointing at or focusing a session's line marks all its parts, on this day and others. */
  const linkProps = (sessionId: string) => ({
    // A move and not an enter, as a page that scrolls brings line after line under a pointer at rest.
    onMouseMove: () => onLink(sessionId),
    onMouseLeave: () => onLink(null),
    onFocus: () => onLink(sessionId),
    onBlur: () => onLink(null),
  });
  const showCard = (sessionId: string, anchor: Element) => {
    if (!frame.current) return;
    onLink(sessionId);
    setCard({ sessionId, style: cardPosition(anchor.getBoundingClientRect(), frame.current.getBoundingClientRect()) });
  };
  const cardSession = card ? sessionsById.get(card.sessionId) : undefined;
  // Outlines fade out past an open end, like the play they mark.
  const outlineMask = (part: StripPart) => {
    const from = part.openStart ? `transparent, black ${BLEED_PX}px` : "black";
    const to = part.openEnd ? `black calc(100% - ${BLEED_PX}px), transparent` : "black";
    return `linear-gradient(to right, ${from}, ${to})`;
  };

  return (
    <section
      id={dayId(dayKey)}
      tabIndex={-1}
      className="flex scroll-mt-6 flex-col gap-5 border-b border-rule py-7 outline-none xl:flex-row xl:gap-10"
    >
      <div className="flex shrink-0 flex-wrap items-baseline gap-x-4 gap-y-1 xl:block xl:w-[210px] 2xl:w-[240px]">
        {/* Its letters reach past a line this tight, so the padding keeps them off the date under it at any text size. */}
        <h2 className={cn("font-display text-story leading-none pb-[0.2em] transition-colors", flashed && "text-accent")}>
          {formatDate(day.start, { weekday: "long" })}
        </h2>
        <div className="text-xs text-faint xl:mt-1.5">
          {formatDate(day.start, { day: "numeric", month: "long" })}
        </div>
        <div className="ml-auto text-row font-medium text-soft tabular-nums xl:mt-3 xl:ml-0">{formatHoursMinutes(day.playedMs)}</div>
      </div>

      <div className="flex min-w-0 flex-1 flex-col gap-3.5">
        <div>
          <div ref={frame} className="relative">
            <div aria-hidden="true" className="relative h-2.5 rounded-full bg-raised">
              {day.runs.map((run) => (
                <PlayBlock
                  key={run.start_ms}
                  run={run}
                  day={day.start}
                  fillOf={fillOf}
                  markOf={markOf}
                  openStart={runOpenStart(run)}
                  openEnd={runOpenEnd(run)}
                />
              ))}
              {parts
                .filter((part) => part.session.id === linked)
                .map((part) => (
                  <span
                    key={`outline-${part.place.left}`}
                    className={cn(
                      "pointer-events-none absolute border-[1.5px]",
                      part.openStart ? "border-l-0" : "rounded-l-full",
                      part.openEnd ? "border-r-0" : "rounded-r-full",
                    )}
                    style={{
                      top: -OUTLINE_GAP_PX,
                      bottom: -OUTLINE_GAP_PX,
                      left: part.openStart ? -BLEED_PX : `calc(${part.place.left}% - ${OUTLINE_GAP_PX}px)`,
                      right: part.openEnd
                        ? -BLEED_PX
                        : `calc(${100 - part.place.left - part.place.width}% - ${OUTLINE_GAP_PX}px)`,
                      borderColor: markOf(part.session.game_id),
                      maskImage: outlineMask(part),
                    }}
                  />
                ))}
              {/* Shorter parts on top, so a session beside a long one can still be pointed at. */}
              {[...parts]
                .sort((a, b) => b.place.width - a.place.width)
                .map((part) => (
                  <span
                    key={`hit-${part.session.id}-${part.place.left}`}
                    data-layout-hover
                    className="absolute"
                    style={{
                      left: `${part.place.left}%`,
                      width: `${part.place.width}%`,
                      top: -HIT_SLOP_PX,
                      bottom: -HIT_SLOP_PX,
                    }}
                    onMouseMove={(event) => pointed.onto(`${part.session.id} ${part.startMs}`) && showCard(part.session.id, event.currentTarget)}
                    onMouseLeave={() => {
                      pointed.off();
                      onLink(null);
                      setCard(null);
                    }}
                  />
                ))}
            </div>
            <div
              aria-hidden="true"
              className="mt-1.5 flex justify-between font-mono text-tick text-faint"
              data-layout-allow="near-miss -- an hour mark sits where its hour falls, and what lines up with it does so by chance"
            >
              {TICKS.map((hour) => (
                <span key={hour}>{String(hour).padStart(2, "0")}</span>
              ))}
            </div>
            {card && cardSession && (
              <SessionCard
                session={cardSession}
                shares={sharesOf(cardSession.id)}
                day={day.start}
                title={titleOf(cardSession.game_id)}
                mark={markOf(cardSession.game_id)}
                style={card.style}
              />
            )}
          </div>
          {day.groups.length > 0 && (
            <div className="mt-2.5 flex flex-col gap-1.5">
              {day.groups.map((group) => (
                <p key={group.game_ids.join()} className="flex items-center gap-2.5 text-ui text-faint">
                  <span
                    aria-hidden="true"
                    className="h-2.5 w-6 shrink-0 rounded-full"
                    style={{ backgroundImage: hatch(group.game_ids.map(markOf)) }}
                  />
                  {sideBySideSentence(group, titleOf)}
                </p>
              ))}
            </div>
          )}
        </div>

        {continued.map((session) => {
          const shares = sharesOf(session.id);
          const share = shares.find((each) => each.day === dayKey);
          if (!share) return null;
          const started = parseVaultimeDate(session.started_at_wall);
          const phrase = continuedPhrase(session, titleOf(session.game_id), day.start, {
            throughDay: share.into_next,
            earlier: dayKey < toDayKey(started),
          });
          const mark = markOf(session.game_id);
          const ended = session.ended_at_wall ? parseVaultimeDate(session.ended_at_wall) : null;
          // Its part of this day, from where it began or to where it ended
          // when that lies on another day, as with play past midnight.
          const partStart = share.from_before && started < day.start ? started : new Date(share.start_ms);
          const partEnd = ended && !(share.into_next && ended >= startOfDay(day.start, 1)) ? new Date(share.end_ms) : ended;
          return (
            <EntryRow
              key={`continued-${session.id}`}
              id={entryId(session.id, dayKey)}
              tabIndex={-1}
              {...linkProps(session.id)}
              className="outline-none"
              when={formatSpanOnDay(partStart, partEnd, day.start)}
              whenStyle={linked === session.id ? { color: mark } : undefined}
              lead={<EntryCover summary={byGame.get(session.game_id)} title={titleOf(session.game_id)} />}
            >
              <p className="font-prose text-story-sm leading-snug text-pretty text-soft">
                <PhraseText phrase={{ before: phrase.before, em: phrase.em }} emColor={mark} emFill={fillFor(session.game_id)} />
                {phrase.middle}
                {/* A link is a box of its own, so the stop after it is kept on its line. */}
                <span className="whitespace-nowrap">
                  <JumpLink
                    label={`${phrase.link}, where this session began`}
                    onClick={() => onJump(session.id, startOfDay(started))}
                  >
                    {phrase.link}
                  </JumpLink>
                  {!phrase.after && "."}
                </span>
                {phrase.after && `${phrase.after}.`}
              </p>
              <div className="mt-1 text-ui text-faint">
                <ContinuedAmounts share={share} stored={session} />
              </div>
              <MarkRows marks={marksOf(session.id, dayKey)} title={titleOf(session.game_id)} color={mark} />
            </EntryRow>
          );
        })}
        {[
          ...day.sessionIds.flatMap((id) => {
            const session = sessionsById.get(id);
            return session ? [{ at: session.started_at_wall, session, change: null }] : [];
          }),
          ...day.changes.map((change) => ({ at: change.changed_at, session: null, change })),
        ]
          .sort((a, b) => compareTimes(a.at, b.at))
          .map(({ session, change }) => {
            if (change) {
              const title = titleOf(change.game_id);
              return (
                <EntryRow
                  key={change.id}
                  when={formatClockTime(parseVaultimeDate(change.changed_at))}
                  lead={
                    <span className="flex w-9 shrink-0 justify-center">
                      <GameStatusIcon status={change.status} className="size-4 translate-y-0.5 text-accent" />
                    </span>
                  }
                >
                  <p className="font-prose max-w-[68ch] text-xl leading-snug">
                    <PhraseText phrase={statusSentence(change.status, title, change.played_before_ms, change.id)} />
                  </p>
                </EntryRow>
              );
            }
            if (!session) return null;
            // Listed on the day it began, it names the other days it counts on,
            // those before only once the clock was set back.
            const shares = sharesOf(session.id);
            const earlier = shares.filter((share) => share.day < dayKey);
            const later = shares.filter((share) => share.day > dayKey);
            const msOf = (some: DayShare[]) => some.reduce((sum, share) => sum + share.runtime_ms, 0);

            const ended = session.ended_at_wall ? parseVaultimeDate(session.ended_at_wall) : null;
            const screenshots = screenshotsOf(session.id);
            const copies = copiesOf(session.id);
            return (
              <div
                key={session.id}
                id={entryId(session.id, dayKey)}
                tabIndex={-1}
                {...linkProps(session.id)}
                className="outline-none"
              >
                <SessionLine
                  session={session}
                  events={events}
                  gameTitle={titleOf(session.game_id)}
                  titleColor={markOf(session.game_id)}
                  titleFill={fillFor(session.game_id)}
                  before={beforeOf(session.id)}
                  when={formatSpanOnDay(parseVaultimeDate(session.started_at_wall), ended, day.start)}
                  cover={<EntryCover summary={byGame.get(session.game_id)} title={titleOf(session.game_id)} />}
                  highlighted={linked === session.id}
                  marks={
                    <MarkRows
                      marks={marksOf(session.id, dayKey)}
                      title={titleOf(session.game_id)}
                      color={markOf(session.game_id)}
                    />
                  }
                  pictures={
                    screenshots && (
                      <ScreenshotStrip
                        screenshots={screenshots}
                        onOpen={(index) => onOpenScreenshot(session.id, index)}
                      />
                    )
                  }
                  copies={copies}
                  ownCopy={ownCopyOf(session.id)}
                  corrections={corrections}
                  amountsNote={
                    (earlier.length > 0 || later.length > 0) && (
                      <>
                        {earlier.length > 0 && (
                          <>
                            {setBackLead(msOf(earlier))}
                            <span className="whitespace-nowrap">
                              <DayLinks shares={earlier} day={day.start} onJump={(target) => onJump(session.id, target)} />.
                            </span>
                            {later.length > 0 && " "}
                          </>
                        )}
                        {later.length > 0 && (
                          <>
                            {afterMidnightLead(msOf(later))}
                            <span className="whitespace-nowrap">
                              <DayLinks shares={later} day={day.start} onJump={(target) => onJump(session.id, target)} />.
                            </span>
                          </>
                        )}
                      </>
                    )
                  }
                  bordered={false}
                  note={notes[session.id]}
                  copyNotes={foldedNotes(session, copies, notes)}
                  onSaveNote={(note) => onSaveNote(session.id, note)}
                  onCorrected={onCorrected}
                />
              </div>
            );
          })}
      </div>
    </section>
  );
});
