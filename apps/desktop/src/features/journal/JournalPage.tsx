// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useLocation, useSearchParams } from "react-router";
import { CalendarDays, ChevronLeft, ChevronRight } from "lucide-react";
import { FirstPlay } from "@/components/layout/FirstPlay";
import { Notice, PageHeader, StepButton } from "@/components/layout/Page";
import { PhraseText } from "@/components/media/PhraseText";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/features/appearance/appearance-context";
import { useLibrary, usePlaying } from "@/features/library/library-context";
import { useSettings } from "@/features/settings/settings-context";
import { useHistoryState } from "@/features/shell/history";
import { useStepKeys } from "@/features/shell/shortcuts";
import { DAYS_PER_WEEK, JOURNAL_LINK_FLASH_MS, LIVE_TOTALS_REFRESH_MS } from "@/lib/constants";
import { markColors, tintForTitle } from "@/lib/game-tint";
import { lineKey, lineMarks, type LineMark } from "@/lib/marks";
import { recapMonthOf } from "@/lib/month-recap";
import { weekSentence } from "@/lib/sentences";
import { SETTINGS } from "@/lib/settings";
import { monthKey, monthStats, parseMonthKey } from "@/lib/stats";
import * as api from "@/lib/tauri";
import { formatDate, isoWeekNumber, isoWeekYear, parseVaultimeDate, startOfDay, startOfWeek, toDayKey } from "@/lib/time";
import type { FoldedCopies } from "@/lib/sessions";
import type { DayShare, JournalWeekPlay, Session, SessionEvent, SessionScreenshots } from "@/lib/types";
import { useRefreshWhile } from "@/lib/use-refresh-while";
import { holdInView, scrollMotion } from "@/lib/anchors";
import { describeError } from "@/lib/utils";
import { DaySection } from "./DaySection";
import { ScreenshotViewer } from "./ScreenshotViewer";
import { MonthRecapPanel, type MonthRecapRead } from "./MonthRecapPanel";
import { WeekGames } from "./WeekGames";
import {
  dayId,
  entryId,
  hasSession,
  journalDays,
  jumpEntry,
  leadingShare,
  linesOfDays,
  longestSession,
  weekStart,
  weeksBack,
} from "./week";

/**
 * Chromium, which WebView2 runs on, opens a date picker for a date field.
 * WebKitGTK may not, so there the field itself shows up to type a day.
 */
const HAS_DATE_PICKER = typeof navigator !== "undefined" && /Chrome\//.test(navigator.userAgent);

const NO_SHARES: DayShare[] = [];
const NO_MARKS: LineMark[] = [];

/** The Monday of the week of `day` ("2026-09-28"), not after this week's, or this week's without a day. */
function mondayOf(day: string | null): string {
  return toDayKey(weekStart(weeksBack(day), new Date()));
}

/** The week of `day` to keep, null for this week, which moves on with the clock. */
function keptWeek(day: string | null): string | null {
  return weeksBack(day) === 0 ? null : mondayOf(day);
}

/**
 * The line `sessionId` shows on among `sessions`: its own, or for a copy of
 * phone play folded into another line, that line, which may begin in
 * another week. Null for none or one not there.
 */
function lineOf(sessions: Session[], folded: FoldedCopies, sessionId: string | null): Session | null {
  if (!sessionId) return null;
  const line = Object.entries(folded.lines).find(([, copies]) => copies.includes(sessionId))?.[0] ?? sessionId;
  return sessions.find((session) => session.id === line) ?? null;
}

/** The day a line stands under, the day its session began. */
function lineDay(line: Session): string {
  return toDayKey(parseVaultimeDate(line.started_at_wall));
}

/** Play history week by week, one sentence per session. */
export function JournalPage() {
  // A running session's line takes its times from the poll on its own.
  const { sessions, folded, summaries, looks, statusChanges, notes, saveNote, refresh, today, loaded } = useLibrary();
  const playing = usePlaying().size > 0;
  const { get: setting } = useSettings();
  const { accentHues, mode } = useAppearance();
  // The Monday of the week asked for, null for this week, so a page left
  // open moves on with a new week. `?day=2026-09-28` opens the week of that
  // day and goes to the day, as the stats page asks for, unless back or
  // forward return to a week paged to. `?session=<id>` does the same for
  // the week of a session's line and goes to the line, as a note found in
  // the command palette asks for.
  const [params] = useSearchParams();
  const { key: place } = useLocation();
  const askedSession = params.get("session");
  const [pickedWeek, setPickedWeek, returned] = useHistoryState("journal-week", () => {
    const line = lineOf(sessions, folded, askedSession);
    return keptWeek(params.get("day") ?? (line && lineDay(line)));
  });
  const askedDay = returned ? null : params.get("day");
  const monday = pickedWeek ?? mondayOf(null);
  const thisWeek = monday === mondayOf(null);
  // The week on the page as the core worked it out, with the month its recap
  // tells of. It stays until the next one comes, so moving between weeks
  // does not flash an empty page.
  const [shown, setShown] = useState<{ monday: string; play: JournalWeekPlay; recap: MonthRecapRead | null } | null>(
    null,
  );
  const [weekError, setWeekError] = useState<string | null>(null);
  const [events, setEvents] = useState<SessionEvent[]>([]);
  const dateInput = useRef<HTMLInputElement>(null);
  // Where the focus goes once the recap of the month it was on is put away.
  const heading = useRef<HTMLHeadingElement>(null);
  const goButton = useRef<HTMLButtonElement>(null);
  // Shown as a field to type a day in where the webview has no date picker.
  const [typingDay, setTypingDay] = useState(false);
  // Why a typed day leads nowhere, with the week it was typed on, so it goes once the page moves to another.
  const [dayProblem, setDayProblem] = useState<{ monday: string; text: string } | null>(null);
  if (dayProblem && dayProblem.monday !== monday) setDayProblem(null);
  // Counts the player's tries to read again what failed.
  const [attempt, setAttempt] = useState(0);
  const readAgain = () => setAttempt((count) => count + 1);

  // Read again when a session starts or ends, when a status changes, on a
  // new day, and while a game runs and this week is on the page, as its time
  // grows.
  const refreshed = useRefreshWhile(playing && thisWeek, LIVE_TOTALS_REFRESH_MS);
  // The month before, above this week on the first days of a month until it
  // is put away on this device. It is read with the week, so both land
  // before a jump goes and the week never moves as the recap comes in.
  const recapAsked = thisWeek ? recapMonthOf(today) : null;
  const recapKey =
    recapAsked && setting(SETTINGS.monthRecapPutAway) !== monthKey(recapAsked.year, recapAsked.month)
      ? monthKey(recapAsked.year, recapAsked.month)
      : null;
  // The last read of the month, with what it was read for. Only the
  // sessions change a past month, so the week's reads while a game runs
  // take it as it is, still landing with the week.
  const recapRead = useRef<{
    key: string;
    sessions: Session[];
    attempt: number;
    read: Promise<MonthRecapRead>;
  } | null>(null);
  useEffect(() => {
    let cancelled = false;
    // A month that does not read leaves the week to show, with its notice in the recap's place.
    const asked = parseMonthKey(recapKey);
    let recap: Promise<MonthRecapRead | null> = Promise.resolve(null);
    if (recapKey && asked) {
      let last = recapRead.current;
      if (last?.key !== recapKey || last.sessions !== sessions || last.attempt !== attempt) {
        const read = api.getMonthPlay(asked.year, asked.month + 1).then(
          (month): MonthRecapRead => ({ key: recapKey, stats: monthStats(asked.year, asked.month, month), now: new Date() }),
          (error): MonthRecapRead => {
            // A month that did not read goes again with the week's next read.
            if (recapRead.current?.read === read) recapRead.current = null;
            return { key: recapKey, error: describeError(error) };
          },
        );
        last = { key: recapKey, sessions, attempt, read };
        recapRead.current = last;
      }
      recap = last.read;
    }
    Promise.all([api.getJournalWeek(monday), recap])
      .then(([play, month]) => {
        if (cancelled) return;
        setShown({ monday, play, recap: month });
        setWeekError(null);
      })
      .catch((error) => {
        if (!cancelled) setWeekError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [monday, sessions, statusChanges, today, refreshed, attempt, recapKey]);

  // Only titles, covers and tints show here, which stay while a running game's time moves.
  const byGame = looks;
  // What each line's wording weighs it against, read with the week, so a line never compares it with another read.
  const beforeOf = useCallback((sessionId: string) => shown?.play.before[sessionId], [shown]);
  // The week's sessions as the core read them with the week, so its lines and its numbers agree.
  const sessionsById = useMemo(
    () => new Map((shown?.play.sessions ?? []).map((session) => [session.id, session])),
    [shown],
  );
  const days = useMemo(() => (shown ? journalDays(shown.play) : []), [shown]);
  const sharesOf = useCallback((sessionId: string) => shown?.play.shares[sessionId] ?? NO_SHARES, [shown]);
  const copiesOf = useCallback(
    (sessionId: string) =>
      (shown?.play.copies[sessionId] ?? []).flatMap((id) => {
        const copy = sessionsById.get(id);
        return copy ? [copy] : [];
      }),
    [shown, sessionsById],
  );
  const ownCopyOf = useCallback((sessionId: string) => shown?.play.own_copies[sessionId], [shown]);
  const weekGames = shown?.play.games;

  // The session whose parts are marked on every day, while one of them is
  // pointed at or focused, or for a moment after a jump between them.
  const [linked, setLinked] = useState<string | null>(null);
  // The line or day a jump goes to, scrolled to once its week is on the page.
  const jumpTarget = useRef<string | null>(askedDay ? dayId(askedDay) : null);
  // The session and day a jump to a line goes to, worked out once its week
  // is on the page, which knows the line a copy of phone play folded into.
  const jumpLine = useRef<{ sessionId: string; dayKey: string } | null>(null);
  const flashTimer = useRef<number | undefined>(undefined);
  // Ends the hold of the last jump on its line or day.
  const releaseJump = useRef<() => void>(() => {});
  // The day whose name is marked for a moment after a jump to it.
  const [flashedDay, setFlashedDay] = useState<string | null>(askedDay);
  const dayFlashTimer = useRef<number | undefined>(undefined);
  const goToDay = useCallback(
    (dayKey: string) => {
      jumpTarget.current = dayId(dayKey);
      jumpLine.current = null;
      setPickedWeek(keptWeek(dayKey));
      setFlashedDay(dayKey);
    },
    [setPickedWeek],
  );
  /** Ends the mark of a session's parts after a moment. */
  const unmarkLater = useCallback((sessionId: string) => {
    window.clearTimeout(flashTimer.current);
    flashTimer.current = window.setTimeout(
      () => setLinked((current) => (current === sessionId ? null : current)),
      JOURNAL_LINK_FLASH_MS,
    );
  }, [setLinked]);
  /** Marks the parts of a session on every day for a moment. */
  const flashLine = useCallback(
    (sessionId: string) => {
      setLinked(sessionId);
      unmarkLater(sessionId);
    },
    [setLinked, unmarkLater],
  );
  const jumpTo = useCallback(
    (sessionId: string, day: Date) => {
      const dayKey = toDayKey(day);
      jumpTarget.current = entryId(sessionId, dayKey);
      jumpLine.current = { sessionId, dayKey };
      setPickedWeek(keptWeek(dayKey));
      flashLine(sessionId);
    },
    [setPickedWeek, flashLine],
  );
  // The line the address asks for, gone to once at each place of the
  // history that asks, once the library is read, also on a page open
  // already. A session the library does not hold, as one removed since,
  // leaves the week as it is. A return to the place keeps where it was left.
  const askedLine = returned ? null : askedSession;
  const [lineAsked, setLineAsked] = useState<{ place: string; line: Session | null } | null>(null);
  if (askedLine && loaded && lineAsked?.place !== place) {
    const line = lineOf(sessions, folded, askedLine);
    setLineAsked({ place, line });
    if (line) {
      setPickedWeek(keptWeek(lineDay(line)));
      setLinked(line.id);
    }
  }
  // Its jump, set before the jump below runs, which goes once its week is on the page.
  useEffect(() => {
    const line = lineAsked?.line;
    if (!line) return;
    jumpTarget.current = entryId(line.id, lineDay(line));
    jumpLine.current = { sessionId: line.id, dayKey: lineDay(line) };
    unmarkLater(line.id);
  }, [lineAsked, unmarkLater]);
  useEffect(() => {
    if (!jumpTarget.current || !shown || shown.monday !== monday) return;
    const day = jumpTarget.current.startsWith(dayId(""));
    if (jumpLine.current) {
      const entry = jumpEntry(shown.play, days, jumpLine.current.sessionId, jumpLine.current.dayKey);
      jumpTarget.current = entry.id;
      // Marked again from when it shows, as reading a week can take longer than a mark lasts.
      flashLine(entry.sessionId);
    }
    const target = document.getElementById(jumpTarget.current);
    jumpTarget.current = null;
    jumpLine.current = null;
    if (day) {
      window.clearTimeout(dayFlashTimer.current);
      dayFlashTimer.current = window.setTimeout(() => setFlashedDay(null), JOURNAL_LINK_FLASH_MS);
    }
    // A day without play has no section, so the week stays at its top.
    if (!target) return;
    target.focus({ preventScroll: true });
    // Screenshots are read after the week and can still grow the days above it.
    releaseJump.current();
    releaseJump.current = holdInView(target, { block: day ? "start" : "center", behavior: scrollMotion() });
  });
  useEffect(
    () => () => {
      window.clearTimeout(flashTimer.current);
      window.clearTimeout(dayFlashTimer.current);
      releaseJump.current();
    },
    [],
  );

  // A game keeps one color through the week, the main color of its artwork,
  // nudged only when it would look like a game that showed up earlier. A fixed
  // accent stays free for active time, the game accent is a game's own color.
  const { markOf, fillOf } = useMemo(() => {
    const paletteOf = (gameId: string) => {
      const summary = byGame.get(gameId);
      return (summary?.tint ?? tintForTitle(summary?.game.title ?? "")).colors;
    };
    const games = weekGames ?? [];
    const weekMarks = markColors(games.map(paletteOf), accentHues, mode);
    const marks = new Map(games.map((gameId, index) => [gameId, weekMarks[index]]));
    const markFor = (gameId: string) => marks.get(gameId) ?? markColors([paletteOf(gameId)], [], mode)[0];
    return {
      markOf: (gameId: string) => markFor(gameId).color,
      fillOf: (gameId: string) => markFor(gameId).fill,
    };
  }, [weekGames, byGame, accentHues, mode]);

  const onCorrected = useCallback(() => void refresh(), [refresh]);
  // The marks under each line, picked from those the core found with the week.
  const shownMarks = useMemo(() => {
    const copies = shown?.play.copies ?? {};
    const lineOfCopy = new Map(Object.entries(copies).flatMap(([line, folded]) => folded.map((copy) => [copy, line])));
    return lineMarks(shown?.play.milestones ?? [], linesOfDays(days, sessionsById, sharesOf), {
      weekLongest: longestSession(days, sessionsById),
      startDay: (sessionId) => {
        const session = sessionsById.get(sessionId);
        return session ? toDayKey(parseVaultimeDate(session.started_at_wall)) : null;
      },
      lineOf: (sessionId) => lineOfCopy.get(sessionId) ?? sessionId,
    });
  }, [shown, days, sessionsById, sharesOf]);
  const marksOf = useCallback(
    (sessionId: string, dayKey: string) => shownMarks.get(lineKey(sessionId, dayKey)) ?? NO_MARKS,
    [shownMarks],
  );

  // Events explain flagged sessions and skipped sleep. Only the sessions of this week are loaded.
  const weekIds = [
    ...new Set(days.flatMap((day) => [...day.sessionIds, ...day.parts.map((part) => part.session_id)])),
  ]
    .sort()
    .join(",");
  const [eventsError, setEventsError] = useState<string | null>(null);
  useEffect(() => {
    let cancelled = false;
    (weekIds ? api.getNotableEventsForSessions(weekIds.split(",")) : Promise.resolve([]))
      .then((next) => {
        if (cancelled) return;
        setEvents(next);
        setEventsError(null);
      })
      .catch((error) => {
        if (!cancelled) setEventsError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [weekIds, sessions, attempt]);

  // Steam screenshots of the sessions that began in the week, read from Steam's folder each time.
  const [screenshots, setScreenshots] = useState<Map<string, SessionScreenshots>>(() => new Map());
  const [screenshotsError, setScreenshotsError] = useState<string | null>(null);
  const startedIds = days.flatMap((day) => day.sessionIds).sort().join(",");
  const showScreenshots = setting(SETTINGS.journalScreenshots);
  const [viewing, setViewing] = useState<{ sessionId: string; index: number } | null>(null);
  useEffect(() => {
    let cancelled = false;
    (startedIds && showScreenshots ? api.getSessionScreenshots(startedIds.split(",")) : Promise.resolve([]))
      .then((found) => {
        if (cancelled) return;
        setScreenshots(new Map(found.map((each) => [each.session_id, each])));
        setScreenshotsError(null);
        // A viewer whose screenshot went away closes for good, never to open again by itself.
        setViewing((open) =>
          open && found.some((each) => each.session_id === open.sessionId && open.index < each.shots.length)
            ? open
            : null,
        );
      })
      .catch((error) => {
        if (!cancelled) setScreenshotsError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [startedIds, showScreenshots, sessions, attempt]);
  const screenshotsOf = useCallback((sessionId: string) => screenshots.get(sessionId), [screenshots]);
  const openScreenshot = useCallback((sessionId: string, index: number) => setViewing({ sessionId, index }), []);

  const firstStart = shown?.play.first_start;
  const earliest = useMemo(() => (firstStart ? parseVaultimeDate(firstStart) : null), [firstStart]);
  const asked = parseVaultimeDate(monday);
  const canGoBack = earliest !== null && startOfWeek(earliest) < asked;
  const stepWeek = (by: -1 | 1) => {
    if (by < 0 ? canGoBack : !thisWeek) setPickedWeek(keptWeek(toDayKey(startOfDay(asked, by * DAYS_PER_WEEK))));
  };
  useStepKeys(stepWeek);

  const failed = weekError && (
    <Notice tone="warning">
      <span>The week could not be read: {weekError}</span>
      <Button variant="outline" size="sm" onClick={readAgain}>
        Try again
      </Button>
    </Notice>
  );
  if (!loaded) return null;
  // Once a week was shown, the header and its steps stay. A week that could
  // not be read heads its notice in place of the week, so the steps go on from it.
  if (!shown) return failed ? <div className="px-(--gutter) pt-12">{failed}</div> : null;

  const { play } = shown;
  const headed = failed ? monday : shown.monday;
  const start = parseVaultimeDate(headed);
  const shownOffset = weeksBack(headed);
  const titleOfSession = (sessionId: string | undefined) => {
    const session = sessionId ? sessionsById.get(sessionId) : undefined;
    return (session && byGame.get(session.game_id)?.game.title) ?? "";
  };
  const goToTyped = (day: string) => {
    if (!typingDay) return;
    setTypingDay(false);
    if (!day || earliest === null) return setDayProblem(null);
    const whole = /^\d{4}-\d{2}-\d{2}$/.test(day);
    if (whole && day >= toDayKey(earliest) && day <= toDayKey(now)) {
      setDayProblem(null);
      goToDay(day);
      return;
    }
    // A day before the first session or after today has no week to show.
    setDayProblem({
      monday,
      text: `Pick a day from ${formatDate(earliest, { day: "numeric", month: "long", year: "numeric" })} up to today.`,
    });
  };
  const now = new Date();
  const top = play.top_game;
  const title =
    shownOffset === 0
      ? "This week"
      : shownOffset === -1
        ? "Last week"
        : `Week of ${formatDate(start, { day: "numeric", month: "short" })}`;
  const sentence = weekSentence({
    sessionsCount: play.sessions_count,
    runtimeMs: play.played_ms,
    longestDay: play.longest_day ? formatDate(parseVaultimeDate(play.longest_day), { weekday: "long" }) : null,
    daysPlayed: play.days_played,
    topTitle: top ? (byGame.get(top.game_id)?.game.title ?? null) : null,
    topShare: leadingShare(play),
    gamesCount: play.games.length,
    weekNumber: isoWeekNumber(start),
    carriedOver: play.carried_over,
    current: shownOffset === 0,
  });
  // The year the week number counts in, named when it is not this one.
  const weekYear = isoWeekYear(start) === isoWeekYear(now) ? "" : `, ${isoWeekYear(start)}`;
  const longestDay =
    play.longest_day && play.days_played > 1
      ? {
          day: play.longest_day,
          playedMs: days.find((day) => toDayKey(day.start) === play.longest_day)?.playedMs ?? 0,
        }
      : null;

  return (
    <div className="pb-16">
      <PageHeader
        overline={`Journal, week ${isoWeekNumber(start)}${weekYear}`}
        title={title}
        headingRef={heading}
        aside={
          <>
            <StepButton
              ref={goButton}
              label="Go to a day"
              disabled={!earliest}
              onClick={() => {
                try {
                  if (!HAS_DATE_PICKER) throw new Error("no date picker");
                  dateInput.current?.showPicker();
                } catch {
                  setTypingDay(true);
                  setTimeout(() => dateInput.current?.focus());
                }
              }}
            >
              <CalendarDays className="size-[17px]" strokeWidth={1.8} />
            </StepButton>
            <input
              ref={dateInput}
              type="date"
              aria-label="Go to a day"
              tabIndex={typingDay ? 0 : -1}
              className={
                typingDay
                  ? "h-9 rounded-md border border-rule bg-raised px-2 font-mono text-ui text-text"
                  : "sr-only"
              }
              min={earliest ? toDayKey(earliest) : undefined}
              max={toDayKey(now)}
              // A picker hands over a whole day. A field typed in has one as
              // soon as each part holds a digit, so it goes on Enter or blur.
              onChange={(event) => {
                if (!typingDay && event.target.value) goToDay(event.target.value);
              }}
              // Enter leaves the field for its button, and the blur goes to the day.
              onKeyDown={(event) => {
                if (event.key === "Enter") goButton.current?.focus();
              }}
              onBlur={(event) => goToTyped(event.currentTarget.value)}
            />
            <StepButton
              label="Previous week"
              disabled={!canGoBack}
              onClick={() => stepWeek(-1)}
            >
              <ChevronLeft className="size-[18px]" strokeWidth={1.8} />
            </StepButton>
            <StepButton
              label="Next week"
              disabled={thisWeek}
              onClick={() => stepWeek(1)}
            >
              <ChevronRight className="size-[18px]" strokeWidth={1.8} />
            </StepButton>
          </>
        }
      >
        {!failed && <PhraseText phrase={sentence} />}
      </PageHeader>

      <div className="px-(--gutter)">
        {dayProblem && (
          <Notice tone="warning" className="mt-6">
            {dayProblem.text}
          </Notice>
        )}
        {!failed && (eventsError || screenshotsError) && (
          <Notice tone="warning" className="mt-6">
            <span>
              {eventsError && `Vaultime could not read why sessions of this week are flagged: ${eventsError}`}
              {eventsError && screenshotsError && " "}
              {screenshotsError && `Vaultime could not read the Steam screenshots of this week: ${screenshotsError}`}
            </span>
            <Button variant="outline" size="sm" onClick={readAgain}>
              Try again
            </Button>
          </Notice>
        )}
        {failed ? (
          <div className="mt-6">{failed}</div>
        ) : earliest === null ? null : (
          <>
            {/* The month before, on the first days of a month, only above this week. */}
            {thisWeek && shown.recap && shown.recap.key === recapKey && (
              <MonthRecapPanel read={shown.recap} onTryAgain={readAgain} onPutAway={() => heading.current?.focus()} />
            )}
            <WeekGames
              games={play.split.filter((time) => time.runtime_ms > 0)}
              byGame={byGame}
              fillOf={fillOf}
              longestDay={longestDay}
              onDay={goToDay}
            />
          </>
        )}
        {(failed || earliest === null ? [] : days).map((day) => (
          <DaySection
            key={day.start.getTime()}
            day={day}
            byGame={byGame}
            beforeOf={beforeOf}
            sessionsById={sessionsById}
            sharesOf={sharesOf}
            copiesOf={copiesOf}
            ownCopyOf={ownCopyOf}
            corrections={shown?.play.corrects}
            markOf={markOf}
            fillOf={fillOf}
            events={events}
            notes={notes}
            onSaveNote={saveNote}
            onCorrected={onCorrected}
            marksOf={marksOf}
            screenshotsOf={screenshotsOf}
            onOpenScreenshot={openScreenshot}
            flashed={flashedDay === toDayKey(day.start)}
            linked={linked !== null && hasSession(day, linked) ? linked : null}
            onLink={setLinked}
            onJump={jumpTo}
          />
        ))}
      </div>
      {!failed && earliest === null && (
        <FirstPlay shape="week" title="Your first session starts the journal" hasGames={summaries.length > 0}>
          Each session you play becomes a sentence here, on the day it ran, with how long it took and how much of
          it was active.
        </FirstPlay>
      )}
      <ScreenshotViewer
        title={titleOfSession(viewing?.sessionId)}
        shots={(viewing && screenshots.get(viewing.sessionId)?.shots) ?? []}
        index={viewing?.index ?? null}
        onIndex={(index) => setViewing((current) => current && { ...current, index })}
        onClose={() => setViewing(null)}
      />
    </div>
  );
}
