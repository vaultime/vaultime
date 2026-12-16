// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { Link, useNavigate, useSearchParams } from "react-router";
import { ChevronLeft, ChevronRight, GalleryVerticalEnd, Share } from "lucide-react";
import { ActiveIdleLegend } from "@/components/charts/PlayBars";
import { PeriodBars, type PeriodColumn } from "@/components/charts/PeriodBars";
import { WeekClock } from "@/components/charts/WeekClock";
import { MonthHeatmap, YearHeatmap } from "@/components/charts/YearHeatmap";
import { FirstPlay } from "@/components/layout/FirstPlay";
import { Notice, PageHeader, PageSection, StepButton } from "@/components/layout/Page";
import { StatTiles } from "@/components/layout/StatTiles";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { Button } from "@/components/ui/button";
import { useAppearance } from "@/features/appearance/appearance-context";
import { useLibrary, usePlaying, type GameSummary } from "@/features/library/library-context";
import { useHistoryState } from "@/features/shell/history";
import { useStepKeys } from "@/features/shell/shortcuts";
import {
  MONTHS_PER_YEAR,
  PERIOD_MIN_PLAYED_MS,
  SESSION_LONG_MAX_MS,
  SESSION_PLAIN_MAX_MS,
  SESSION_QUICK_MAX_MS,
  SESSION_SHORT_MAX_MS,
  STATS_IDLE_GAMES,
  STATS_IDLE_MIN_RUNTIME_MS,
  STATS_REFRESH_MS,
  STATS_IDLE_MIN_SHARE,
  STATS_TOP_GAMES,
} from "@/lib/constants";
import { markColors, tintForTitle } from "@/lib/game-tint";
import { monthName, monthRecap, monthSentence, type MonthRecap } from "@/lib/month-recap";
import type { GamePlay } from "@/lib/play-totals";
import { percentOf, rankedPart, tookPercent } from "@/lib/shares";
import { useRefreshWhile } from "@/lib/use-refresh-while";
import { countsAsPlay } from "@/lib/sessions";
import {
  allTimeStats,
  daysSoFar,
  monthKey,
  monthStats,
  parseMonthKey,
  SESSION_SHAPES,
  yearStats,
  type AllTimeStats,
  type MonthStats,
  type SessionShape,
  type YearStats,
} from "@/lib/stats";
import { CAN } from "@/lib/platform";
import * as api from "@/lib/tauri";
import {
  calendarDaysAgo,
  formatDate,
  formatDayAndMonth,
  formatDayRange,
  formatHoursMinutes,
  formatHoursShort,
  parseVaultimeDate,
  startOfDay,
  toDayKey,
} from "@/lib/time";
import type { MonthPlay, YearPlay } from "@/lib/types";
import { describeError } from "@/lib/utils";
import { capitalize, countWords, gameName, numberWords } from "@/lib/words";
import {
  allTimeSentence,
  busiestMonthSentence,
  busiestYearSentence,
  rhythmSentence,
  shapesSentence,
  streakSentence,
  yearSentence,
} from "@/lib/year-sentences";
import { ShareDialog } from "./ShareDialog";

const SHAPES: Record<SessionShape, { label: string; range: string }> = {
  quick: { label: "Quick looks", range: `under ${formatHoursShort(SESSION_QUICK_MAX_MS)}` },
  short: { label: "Short", range: `${formatHoursShort(SESSION_QUICK_MAX_MS)} to ${formatHoursShort(SESSION_SHORT_MAX_MS)}` },
  plain: { label: "Medium", range: `${formatHoursShort(SESSION_SHORT_MAX_MS)} to ${formatHoursShort(SESSION_PLAIN_MAX_MS)}` },
  long: { label: "Long", range: `${formatHoursShort(SESSION_PLAIN_MAX_MS)} to ${formatHoursShort(SESSION_LONG_MAX_MS)}` },
  marathon: { label: "Marathons", range: `${formatHoursShort(SESSION_LONG_MAX_MS)} and more` },
};

/** A bar's width as a percent of `whole`, for styles, as text reads `percentOf`. */
function percent(part: number, whole: number): number {
  return whole > 0 ? Math.round((part / whole) * 100) : 0;
}

/** Whether the page shows one month, one year or every day with play. */
type View = "month" | "year" | "all";

const VIEWS: Record<View, string> = { month: "Month", year: "Year", all: "All time" };

/** A month of a year, January as 0. */
interface Month {
  year: number;
  month: number;
}

/** Months since the year 0, so two compare and step by one. */
const monthIndex = ({ year, month }: Month) => year * MONTHS_PER_YEAR + month;

/** The bars of a year, one per month, named for the card with the year. */
function monthColumns(stats: YearStats): PeriodColumn[] {
  return stats.months.map((play, index) => {
    const month = new Date(stats.year, index, 1);
    return {
      short: formatDate(month, { month: "short" }),
      narrow: formatDate(month, { month: "narrow" }),
      long: formatDate(month, { month: "long", year: "numeric" }),
      play,
    };
  });
}

function yearColumns(stats: AllTimeStats): PeriodColumn[] {
  return stats.years.map(({ year, play }) => ({ short: String(year), long: String(year), play }));
}

/** A month or a year of play, or all of it, in numbers and sentences. */
export function StatsPage() {
  const { sessions, summaries, covers, statusChanges, today, loaded } = useLibrary();
  const playing = usePlaying().size > 0;
  const { accentHues, mode } = useAppearance();
  const navigate = useNavigate();
  const [params, setParams] = useSearchParams();
  // Opened from the buttons, or from the command palette, which shares the
  // year: `?share=1` shows the year and `?share=month` the month.
  const share = params.get("share");
  const sharing = share === "1" || share === "month";
  const setSharing = (open: boolean, what: View = "year") =>
    setParams(open ? { share: what === "month" ? "month" : "1" } : {}, { replace: true });
  // `?month=2026-11` opens a month, as the journal's recap asks for. One
  // still to come, or a key of no month, opens this month.
  const monthParam = parseMonthKey(params.get("month"));
  // The view, the year and the month asked for, which back and forward return to.
  const [chosenView, setView] = useHistoryState<View>("stats-view", () => (params.has("month") ? "month" : "year"));
  const view: View = share === "1" ? "year" : share === "month" ? "month" : chosenView;
  const thisYear = new Date().getFullYear();
  // Null for this year, so a page left open moves on with a new year.
  const [pickedYear, setPickedYear] = useHistoryState<number | null>("stats-year", () => null);
  const askedYear = pickedYear ?? thisYear;
  const goToYear = (year: number) => setPickedYear(year === thisYear ? null : year);
  const thisMonth: Month = { year: thisYear, month: new Date().getMonth() };
  // Null for this month, so a page left open moves on with a new month.
  const [pickedMonth, setPickedMonth] = useHistoryState<string | null>("stats-month", () =>
    monthParam && monthIndex(monthParam) < monthIndex(thisMonth) ? monthKey(monthParam.year, monthParam.month) : null,
  );
  const askedMonth = parseMonthKey(pickedMonth) ?? thisMonth;
  const goToMonth = (year: number, month: number) => {
    const key = monthKey(year, month);
    setPickedMonth(key === monthKey(thisMonth.year, thisMonth.month) ? null : key);
  };
  // The title, which takes the focus from a bar of the year that opened a
  // month, as the bar goes once the month shows.
  const heading = useRef<HTMLHeadingElement>(null);
  const focusHeading = useRef(false);
  const openMonth = (year: number, month: number) => {
    goToMonth(year, month);
    setView("month");
    focusHeading.current = true;
  };
  // The play on the page, which stays until the next comes, so the header
  // and its steps stay while another month or year is read.
  const [play, setPlay] = useState<{ key: string; play: YearPlay; month: MonthPlay | null } | null>(null);
  const [playError, setPlayError] = useState<string | null>(null);
  const key =
    view === "all" ? "all" : view === "month" ? `month-${monthKey(askedMonth.year, askedMonth.month)}` : String(askedYear);
  // Reads again while a game runs and the window is seen, and when it shows again.
  const refreshed = useRefreshWhile(playing, STATS_REFRESH_MS);
  // Counts the player's tries to read again what failed.
  const [attempt, setAttempt] = useState(0);

  // Read again whenever a session starts or ends.
  useEffect(() => {
    let cancelled = false;
    const month = parseMonthKey(key.replace(/^month-/, ""));
    const read: Promise<{ play: YearPlay; month: MonthPlay | null }> =
      key === "all"
        ? api.getAllTimePlay().then((next) => ({ play: next, month: null }))
        : month
          ? api.getMonthPlay(month.year, month.month + 1).then((next) => ({ play: next.play, month: next }))
          : api.getYearPlay(Number(key)).then((next) => ({ play: next, month: null }));
    read
      .then((next) => {
        if (cancelled) return;
        setPlay({ key, ...next });
        setPlayError(null);
      })
      .catch((error) => {
        if (!cancelled) setPlayError(describeError(error));
      });
    return () => {
      cancelled = true;
    };
  }, [key, sessions, refreshed, attempt]);

  const byGame = useMemo(() => new Map(summaries.map((summary) => [summary.game.id, summary])), [summaries]);
  const nameOf = useCallback((gameId: string) => gameName(byGame.get(gameId)?.game.title), [byGame]);
  // As a label or at the start of a sentence.
  const titleOf = useCallback((gameId: string) => nameOf(gameId).start, [nameOf]);
  // Worked out again when the play or the day changes, not each time the
  // share dialog opens or closes.
  const shown = useMemo(() => {
    if (!play) return null;
    const at = new Date();
    const month = parseMonthKey(play.key.replace(/^month-/, ""));
    if (play.key === "all") return { all: allTimeStats(play.play, at), year: null, month: null, now: at };
    if (play.month && month) {
      return { all: null, year: null, month: monthStats(month.year, month.month, play.month), now: at };
    }
    return { all: null, year: yearStats(Number(play.key), play.play), month: null, now: at };
    // eslint-disable-next-line react-hooks/exhaustive-deps -- a new day changes the year or month so far
  }, [play, today]);
  // A color per game for what is shown, the main color of its art, nudged
  // only where two of its games would look alike.
  const labelOf = useMemo(() => {
    const games = (shown?.all ?? shown?.year ?? shown?.month)?.games ?? [];
    const paletteOf = (gameId: string) => {
      const summary = byGame.get(gameId);
      return (summary?.tint ?? tintForTitle(summary?.game.title ?? "")).colors;
    };
    const yearMarks = markColors(games.map((game) => paletteOf(game.gameId)), accentHues, mode);
    const marks = new Map(games.map((game, index) => [game.gameId, yearMarks[index].color]));
    return (gameId: string) => ({ title: titleOf(gameId), color: marks.get(gameId) ?? "var(--soft)" });
  }, [shown, byGame, titleOf, accentHues, mode]);
  const openDay = useCallback((day: Date) => navigate(`/journal?day=${toDayKey(day)}`), [navigate]);

  // The year play first lies in, as the core finds it, which a clock set
  // back while a session ran may place before the first session's start.
  const [firstPlay, setFirstPlay] = useState<Month | null>(null);
  const [firstError, setFirstError] = useState<string | null>(null);
  const [firstAttempt, setFirstAttempt] = useState(0);
  useEffect(() => {
    let cancelled = false;
    api.getFirstPlay().then(
      (first) => {
        if (cancelled) return;
        const at = first ? parseVaultimeDate(first) : null;
        setFirstPlay(at ? { year: at.getFullYear(), month: at.getMonth() } : null);
        setFirstError(null);
      },
      (error) => {
        if (!cancelled) setFirstError(describeError(error));
      },
    );
    return () => {
      cancelled = true;
    };
  }, [sessions, firstAttempt]);
  const earliest = Math.min(firstPlay?.year ?? askedYear, askedYear);
  const stepYear = (by: -1 | 1) => {
    if (view === "year" && (by < 0 ? earliest < askedYear : askedYear < thisYear)) goToYear(askedYear + by);
  };
  // Months go back to the one play first lies in, or to the one asked for before it.
  const earliestMonth = Math.min(firstPlay ? monthIndex(firstPlay) : monthIndex(askedMonth), monthIndex(askedMonth));
  const canStepMonth = (by: -1 | 1) =>
    by < 0 ? earliestMonth < monthIndex(askedMonth) : monthIndex(askedMonth) < monthIndex(thisMonth);
  const stepMonth = (by: -1 | 1) => {
    if (view === "month" && canStepMonth(by)) goToMonth(askedMonth.year, askedMonth.month + by);
  };
  useStepKeys((by) => (view === "month" ? stepMonth(by) : stepYear(by)));

  // A year or month without a minute of play has no picture, so a share the palette asked for goes again.
  const shared = shown?.year ?? shown?.month ?? null;
  // The play read for the view on the page, never the last view's while the next is read.
  const fresh = play?.key === key;
  const nothingToShare = sharing && fresh && shared !== null && shared.playedMs < PERIOD_MIN_PLAYED_MS;
  useEffect(() => {
    if (nothingToShare) setSharing(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps -- once it turns true, setSharing is new each render
  }, [nothingToShare]);
  // The month shows its play, or why it could not be read, in place of the year's bars.
  const monthShows = view === "month" && (fresh || playError !== null);
  useEffect(() => {
    // A month left before it showed takes no focus when it opens later.
    if (view !== "month") focusHeading.current = false;
    if (!monthShows || !focusHeading.current) return;
    focusHeading.current = false;
    heading.current?.focus();
  }, [view, monthShows]);

  const failed = playError && (
    <Notice tone="warning">
      <span>
        {view === "all" ? "Your play" : view === "month" ? "The month" : "The year"} could not be read: {playError}
      </span>
      <Button variant="outline" size="sm" onClick={() => setAttempt((count) => count + 1)}>
        Try again
      </Button>
    </Notice>
  );
  if (!loaded) return null;
  // Once play was shown, the header and its steps stay. A view that could not
  // be read heads its notice in place of the play, so the steps go on from it.
  if (!shown) return failed ? <div className="px-(--gutter) pt-12">{failed}</div> : null;

  const { all, year: yearShown, month: monthShown, now: shownAt } = shown;
  const stats: AllTimeStats | YearStats | MonthStats | null = all ?? yearShown ?? monthShown;
  if (!stats) return null;
  const allHeaded = failed ? view === "all" : all !== null;
  // The month the header names: the one asked for while it could not be read.
  const headedMonth: Month | null = failed ? (view === "month" ? askedMonth : null) : monthShown;
  const year = failed ? askedYear : (yearShown?.year ?? askedYear);
  const current = year === thisYear;
  const monthCurrent = headedMonth !== null && monthIndex(headedMonth) === monthIndex(thisMonth);
  const recap: MonthRecap | null =
    monthShown &&
    monthRecap({
      stats: monthShown,
      statusChanges,
      // Hidden games count in the hours, and the sentence names the one played
      // most, as the rows and tiles name them, while the new and finished games leave them out.
      named: (gameId) => byGame.get(gameId)?.game.is_hidden === false,
      leads: (gameId) => byGame.has(gameId),
      now: shownAt,
    });
  // The game played most, as the core picks it, quoted by the part it ranks by.
  const top = stats.split[0];
  const ranked = rankedPart(top ?? { activeMs: 0, runtimeMs: 0 }, stats);
  // The rows rank by active time, so the longest bar may be another game's.
  const rows = stats.split.filter((game) => game.runtimeMs > 0).slice(0, STATS_TOP_GAMES);
  const longestRowMs = Math.max(0, ...rows.map((game) => game.runtimeMs));
  const sentence = recap
    ? monthSentence(recap, nameOf, shownAt)
    : all
    ? allTimeSentence({
        playedMs: all.playedMs,
        daysPlayed: all.daysPlayed,
        topTitle: top ? nameOf(top.gameId) : null,
        top: ranked,
        gamesCount: all.games.length,
        since: all.firstDay,
      })
    : yearSentence({
        playedMs: stats.playedMs,
        daysPlayed: stats.daysPlayed,
        topTitle: top ? nameOf(top.gameId) : null,
        top: ranked,
        gamesCount: stats.games.length,
        year,
        current,
      });
  // A year without a minute of play has nothing to tell or share, as its sentence says.
  const played = stats.playedMs >= PERIOD_MIN_PLAYED_MS;
  const shares = fresh && played && CAN.shareImages;
  const streak = stats.longestStreak;
  const longest = stats.longest;
  const rhythm = rhythmSentence(stats.weekClock);
  const idleGames = stats.games
    .filter((game) => game.runtimeMs >= STATS_IDLE_MIN_RUNTIME_MS && game.idleMs / game.runtimeMs >= STATS_IDLE_MIN_SHARE)
    .sort((a, b) => b.idleMs / b.runtimeMs - a.idleMs / a.runtimeMs)
    .slice(0, STATS_IDLE_GAMES);
  const daysOf = all
    ? {
        count: all.firstDay ? calendarDaysAgo(all.firstDay, startOfDay(shownAt, 1)) : 0,
        since: all.firstDay ? ` since ${formatDate(all.firstDay, { month: "short", year: "numeric" })}` : "",
      }
    : recap
      ? {
          // A month the history begins in counts from its first day with play.
          count: recap.daysOfMonth,
          since: recap.startedOn ? ` since ${formatDayAndMonth(recap.startedOn)}` : monthCurrent ? " so far" : "",
        }
      : { count: daysSoFar(year, shownAt), since: current ? " so far" : "" };
  const monthTitle =
    headedMonth &&
    (monthCurrent
      ? "This month"
      : monthIndex(headedMonth) === monthIndex(thisMonth) - 1
        ? "Last month"
        : monthName(headedMonth.year, headedMonth.month, shownAt));
  const monthNamed = headedMonth && monthName(headedMonth.year, headedMonth.month, shownAt);

  return (
    <div className="pb-16">
      <PageHeader
        headingRef={heading}
        overline={
          allHeaded
            ? all?.firstDay
              ? `Stats, since ${all.firstDay.getFullYear()}`
              : "Stats"
            : headedMonth
              ? `Stats, ${formatDate(new Date(headedMonth.year, headedMonth.month, 1), { month: "long", year: "numeric" })}`
              : `Stats, ${year}`
        }
        title={
          allHeaded
            ? "All time"
            : (monthTitle ?? (current ? "This year" : year === thisYear - 1 ? "Last year" : String(year)))
        }
        aside={
          <>
            <div role="group" aria-label="Show stats for" className="segmented mr-1">
              {(Object.keys(VIEWS) as View[]).map((each) => (
                <button
                  key={each}
                  type="button"
                  aria-pressed={view === each}
                  onClick={() => setView(each)}
                  className="segment"
                >
                  {VIEWS[each]}
                </button>
              ))}
            </div>
            {view === "month" && (
              <>
                {shares && (
                  <Button variant="outline" className="mr-1" onClick={() => setSharing(true, "month")}>
                    <Share strokeWidth={1.8} />
                    Share your month
                  </Button>
                )}
                {/* The two steps wrap as a pair. */}
                <span className="flex gap-2.5">
                  <StepButton label="Previous month" disabled={!canStepMonth(-1)} onClick={() => stepMonth(-1)}>
                    <ChevronLeft className="size-[18px]" strokeWidth={1.8} />
                  </StepButton>
                  <StepButton label="Next month" disabled={!canStepMonth(1)} onClick={() => stepMonth(1)}>
                    <ChevronRight className="size-[18px]" strokeWidth={1.8} />
                  </StepButton>
                </span>
              </>
            )}
            {view === "year" && (
              <>
                {played && (
                  <Button variant="outline" nativeButton={false} render={<Link to={`/stats/year/${askedYear}`} />}>
                    <GalleryVerticalEnd strokeWidth={1.8} />
                    Year in games
                  </Button>
                )}
                {shares && (
                  <Button variant="outline" className="mr-1" onClick={() => setSharing(true)}>
                    <Share strokeWidth={1.8} />
                    Share your year
                  </Button>
                )}
                {/* The two steps wrap as a pair. */}
                <span className="flex gap-2.5">
                  <StepButton
                    label="Previous year"
                    disabled={earliest >= askedYear}
                    onClick={() => stepYear(-1)}
                  >
                    <ChevronLeft className="size-[18px]" strokeWidth={1.8} />
                  </StepButton>
                  <StepButton
                    label="Next year"
                    disabled={askedYear >= thisYear}
                    onClick={() => stepYear(1)}
                  >
                    <ChevronRight className="size-[18px]" strokeWidth={1.8} />
                  </StepButton>
                </span>
              </>
            )}
          </>
        }
      >
        {!failed && <PhraseText phrase={sentence} />}
      </PageHeader>

      {shared && shares && (
        <ShareDialog open={sharing} onOpenChange={(open) => setSharing(open)} stats={shared} now={shownAt} />
      )}

      {failed && <div className="px-(--gutter) pt-6">{failed}</div>}

      {!failed && firstError && view !== "all" && (
        <div className="px-(--gutter) pt-6">
          <Notice tone="warning">
            <span>How far back your play goes could not be read: {firstError}</span>
            <Button variant="outline" size="sm" onClick={() => setFirstAttempt((count) => count + 1)}>
              Try again
            </Button>
          </Notice>
        </div>
      )}

      {!failed && !sessions.some(countsAsPlay) && (
        <FirstPlay shape="year" title="Your year fills in as you play" hasGames={summaries.length > 0}>
          The days you play light up here, with your hours, your longest streak, your top games and the hours of the
          week you play most.
        </FirstPlay>
      )}

      {!failed && played && (
        <>
          <StatTiles
            label={all ? "All time in numbers" : `${monthNamed ?? year} in numbers`}
            tiles={[
              {
                label: "Played",
                value: formatHoursMinutes(stats.playedMs),
                note: `across ${numberWords(stats.games.length)} game${stats.games.length === 1 ? "" : "s"}`,
              },
              {
                label: "Days played",
                value: String(stats.daysPlayed),
                note: `of ${daysOf.count} ${daysOf.count === 1 ? "day" : "days"}${daysOf.since}`,
                accent: true,
              },
              {
                label: "Longest streak",
                value: `${streak?.days ?? 0} ${streak?.days === 1 ? "day" : "days"}`,
                note:
                  streak && streak.days > 1 ? formatDayRange(streak.start, streak.end, Boolean(all)) : "one day at a time",
              },
              {
                label: "Longest session",
                value: formatHoursMinutes(longest?.counted_runtime_ms ?? 0),
                note: longest
                  ? `${titleOf(longest.game_id)}, ${
                      all
                        ? formatDate(parseVaultimeDate(longest.started_at_wall), {
                            day: "numeric",
                            month: "short",
                            year: "numeric",
                          })
                        : formatDayAndMonth(parseVaultimeDate(longest.started_at_wall))
                    }`
                  : "",
              },
            ]}
          />

          <div className="px-(--gutter)">
            {monthShown && recap ? (
              <>
                <PageSection
                  title="Every day"
                  description={streakSentence(streak, stats.currentStreak, monthCurrent, "month")}
                >
                  <MonthHeatmap
                    // A day the keyboard was on belongs to its month.
                    key={monthKey(monthShown.year, monthShown.month)}
                    year={monthShown.year}
                    month={monthShown.month}
                    beganOn={monthShown.beganOn}
                    days={stats.days}
                    played={stats.played}
                    now={shownAt}
                    labelOf={labelOf}
                    onOpenDay={openDay}
                  />
                </PageSection>
                {recap.newGames.length > 0 && (
                  <PageSection
                    title="New in your journal"
                    description={`${recap.newGames.length === 1 ? "A game" : capitalize(countWords(recap.newGames.length, "game"))} that joined your journal in ${monthNamed}.`}
                  >
                    <CoverList
                      games={recap.newGames.map((game) => ({ gameId: game.gameId, note: `Since ${formatDayAndMonth(game.at)}` }))}
                      titleOf={titleOf}
                      covers={covers}
                    />
                  </PageSection>
                )}
                {recap.finished.length > 0 && (
                  <PageSection
                    title={monthCurrent ? "Finished this month" : `Finished in ${monthNamed}`}
                    description={`${recap.finished.length === 1 ? "A game" : capitalize(countWords(recap.finished.length, "game"))} you marked as finished.`}
                  >
                    <CoverList
                      games={recap.finished.map((game) => ({ gameId: game.gameId, note: `On ${formatDayAndMonth(game.at)}` }))}
                      titleOf={titleOf}
                      covers={covers}
                    />
                  </PageSection>
                )}
              </>
            ) : all ? (
              <PageSection title="Year by year" description={busiestYearSentence(all.years) ?? undefined}>
                <PeriodBars columns={yearColumns(all)} label="Active and idle time for each year" labelOf={labelOf} />
              </PageSection>
            ) : (
              <PageSection wide title="Every day" description={streakSentence(streak, stats.currentStreak, current)}>
                <YearHeatmap
                  // A day the keyboard was on belongs to its year.
                  key={year}
                  year={year}
                  days={stats.days}
                  played={stats.played}
                  now={shownAt}
                  labelOf={labelOf}
                  onOpenDay={openDay}
                />
              </PageSection>
            )}

            <PageSection title="When you play" description={rhythm ? <PhraseText phrase={rhythm} /> : undefined}>
              <WeekClock weekClock={stats.weekClock} />
            </PageSection>

            <PageSection
              title="Games"
              description={
                // The part it ranks by, as the core splits the time between the games.
                !top
                  ? undefined
                  : stats.games.length === 1
                    ? `All of your playtime was in ${nameOf(top.gameId).within}.`
                    : `${titleOf(top.gameId)} took ${tookPercent(ranked.partMs, ranked.wholeMs)} % of your ${ranked.active ? "active time" : "playtime"}.`
              }
            >
              <div className="mb-3 flex justify-end">
                <ActiveIdleLegend />
              </div>
              <ol>
                {rows.map((game) => (
                  <GameRow
                    key={game.gameId}
                    game={game}
                    summary={byGame.get(game.gameId)}
                    cover={covers[game.gameId] ?? null}
                    topMs={longestRowMs}
                    share={tookPercent(game.runtimeMs, stats.playedMs)}
                  />
                ))}
              </ol>
            </PageSection>

            {yearShown && (
              <PageSection title="Month by month" description={busiestMonthSentence(yearShown.months, year) ?? undefined}>
                <PeriodBars
                  columns={monthColumns(yearShown)}
                  label={`Active and idle time for each month of ${year}`}
                  labelOf={labelOf}
                  onOpen={(month) => openMonth(yearShown.year, month)}
                  openHints={{ click: "Click to open this month", key: "Enter opens this month" }}
                />
              </PageSection>
            )}

            <PageSection title="Session lengths" description={shapesSentence(stats.shapes) ?? undefined}>
              <ShapeRows shapes={stats.shapes} />
            </PageSection>

            {idleGames.length > 0 && (
              <PageSection
                title="Left running"
                description="Games that kept running while you were away or busy in another window."
              >
                <ol>
                  {idleGames.map((game) => (
                    <li key={game.gameId} className="flex items-center gap-4 border-b border-rule py-3 last:border-b-0">
                      <Cover title={titleOf(game.gameId)} src={covers[game.gameId] ?? null} variant="tile" className="size-9 text-lg" />
                      <div className="min-w-0">
                        <GameLink gameId={game.gameId} title={titleOf(game.gameId)} known={byGame.has(game.gameId)} />
                        <div className="mt-0.5 text-ui text-faint">
                          Idle for {percentOf(game.idleMs, game.runtimeMs)} % of its {formatHoursShort(game.runtimeMs)}
                        </div>
                      </div>
                    </li>
                  ))}
                </ol>
              </PageSection>
            )}
          </div>
        </>
      )}
    </div>
  );
}

/** Games as covers in a row that wraps, each with its title and a short note under it. */
function CoverList({
  games,
  titleOf,
  covers,
}: {
  games: { gameId: string; note: string }[];
  titleOf: (gameId: string) => string;
  covers: Record<string, string>;
}) {
  return (
    <ul className="flex flex-wrap gap-5">
      {games.map(({ gameId, note }) => (
        <li key={gameId} className="w-[calc(120px*var(--body-growth))]">
          <Link
            to={`/library/${gameId}`}
            className="group block rounded-md focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
          >
            <Cover title={titleOf(gameId)} src={covers[gameId] ?? null} className="aspect-[3/4] w-full p-2.5 text-lg" />
            <span className="mt-2 block truncate text-ui text-soft transition-colors group-hover:text-text">
              {titleOf(gameId)}
            </span>
            <span className="block text-xs text-faint">{note}</span>
          </Link>
        </li>
      ))}
    </ul>
  );
}

function GameLink({ gameId, title, known }: { gameId: string; title: string; known: boolean }) {
  if (!known) return <span className="block truncate text-row">{title}</span>;
  return (
    // The title shortens inside, so the link keeps the box that takes a touch.
    <Link to={`/library/${gameId}`} className="block text-row transition-colors hover:text-accent">
      <span className="block truncate">{title}</span>
    </Link>
  );
}

/** A game's part of the time played, as a bar beside the others' and its share. */
function GameRow({
  game,
  summary,
  cover,
  topMs,
  share,
}: {
  game: GamePlay;
  summary: GameSummary | undefined;
  cover: string | null;
  topMs: number;
  share: number;
}) {
  const title = gameName(summary?.game.title).start;
  return (
    <li className="grid grid-cols-[36px_minmax(0,1fr)_auto] items-center gap-x-4 border-b border-rule py-3 last:border-b-0">
      <Cover title={title} src={cover} variant="tile" className="size-9 text-lg" />
      <div className="min-w-0">
        <GameLink gameId={game.gameId} title={title} known={Boolean(summary)} />
        <div
          className="mt-2 flex h-1.5 gap-0.5"
          style={{ width: `${percent(game.runtimeMs, topMs)}%` }}
          title={`${formatHoursMinutes(game.activeMs)} active, ${formatHoursMinutes(game.idleMs)} idle`}
        >
          <span className="rounded-full bg-accent" style={{ width: `${percent(game.activeMs, game.runtimeMs)}%` }} />
          <span className="flex-1 rounded-full bg-idle" />
        </div>
      </div>
      <div className="text-right">
        <div className="text-sm tabular-nums">{formatHoursMinutes(game.runtimeMs)}</div>
        <div className="mt-0.5 text-xs text-faint tabular-nums">{share} %</div>
      </div>
    </li>
  );
}

function ShapeRows({ shapes }: { shapes: Record<SessionShape, number> }) {
  const max = Math.max(1, ...Object.values(shapes));
  return (
    <ol>
      {SESSION_SHAPES.map((shape) => (
        <li
          key={shape}
          className="grid grid-cols-[150px_minmax(0,1fr)_48px] items-center gap-x-4 border-b border-rule py-3 last:border-b-0"
        >
          <div>
            <div className="text-row">{SHAPES[shape].label}</div>
            <div className="text-xs text-faint">{SHAPES[shape].range}</div>
          </div>
          <div className="h-1.5 rounded-full bg-accent/70" style={{ width: `${percent(shapes[shape], max)}%` }} />
          <div className="text-right text-sm tabular-nums">{shapes[shape]}</div>
        </li>
      ))}
    </ol>
  );
}
