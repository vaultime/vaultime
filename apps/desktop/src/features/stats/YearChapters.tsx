// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState, type ReactNode } from "react";
import { LauncherMark } from "@/components/brand/LauncherMark";
import { LogoMark } from "@/components/brand/Logo";
import { Figures } from "@/components/layout/StatTiles";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { StillBlur } from "@/components/media/StillBlur";
import type { GameSummary } from "@/features/library/library-context";
import { BRAND_TINT, tintWash } from "@/lib/game-tint";
import {
  CHART_MIN_BAR_PERCENT,
  DAYS_PER_WEEK,
  HOURS_PER_DAY,
  JOURNAL_TICK_HOURS,
  YEAR_STORY_ART_BLUR_PX,
  YEAR_STORY_COUNT_UP_MS,
  YEAR_STORY_FINISHED_COVERS,
} from "@/lib/constants";
import { launcherTitle, launcherWhere } from "@/lib/launchers";
import type { YearStats } from "@/lib/stats";
import {
  formatClockTime,
  formatDate,
  formatDayAndMonth,
  formatDayRange,
  formatHoursMinutes,
  formatHoursShort,
  startOfDay,
} from "@/lib/time";
import { cn } from "@/lib/utils";
import { rhythmSentence } from "@/lib/year-sentences";
import { chapterTitle, type YearChapter, type YearStory } from "@/lib/year-story";
import { percentOf } from "@/lib/shares";
import { capitalize, countWords, plural, shareWords } from "@/lib/words";

interface ChapterProps {
  story: YearStory;
  stats: YearStats;
  game: (gameId: string) => GameSummary | undefined;
  cover: (gameId: string) => string | null;
  /** Counts the big number up, the first time the chapter shows. */
  animate: boolean;
}

/** The game a chapter is about, whose art fills the card. */
function subjectOf(chapter: YearChapter, story: YearStory): { gameId: string; sharp: boolean } | null {
  const top = story.game?.gameId;
  switch (chapter) {
    case "game":
      return top ? { gameId: top, sharp: true } : null;
    case "longest":
      return story.longest ? { gameId: story.longest.gameId, sharp: true } : null;
    case "week":
      return story.week?.games[0] ? { gameId: story.week.games[0].gameId, sharp: true } : null;
    case "finished":
      return story.finished[0] ? { gameId: story.finished[0].gameId, sharp: false } : null;
    case "rhythm":
    case "launchers":
      return null;
    default:
      return top ? { gameId: top, sharp: false } : null;
  }
}

/**
 * One chapter on a card shaped like a story, with a step for each chapter on
 * top. The window's height sets its size, and in a box under 480px, as on a
 * phone held upright, the width does.
 */
export function StoryCard({
  chapter,
  position,
  count,
  onPick,
  ...props
}: ChapterProps & {
  chapter: YearChapter;
  position: number;
  count: number;
  onPick: (position: number) => void;
}) {
  const subject = subjectOf(chapter, props.story);
  const art = subject ? props.cover(subject.gameId) : null;
  // Without art the card takes its game's tint, as the game's page does, or the tint of pages about no one game.
  const tint = (subject ? props.game(subject.gameId)?.tint : undefined) ?? BRAND_TINT;
  return (
    <article
      aria-label={`${chapterTitle(chapter, props.story)}, chapter ${position + 1} of ${count}`}
      className="@container relative isolate flex aspect-[9/16] h-[clamp(380px,calc(100dvh-250px),640px)] max-w-full shrink-0 flex-col @max-[480px]:h-auto @max-[480px]:w-full overflow-hidden rounded-[18px] bg-surface shadow-2xl ring-1 shadow-scrim/40 ring-glint/8"
    >
      {art && subject?.sharp ? (
        <img
          key={art}
          src={art}
          alt=""
          aria-hidden="true"
          className="absolute inset-0 -z-10 size-full object-cover duration-700 animate-in fade-in motion-reduce:animate-none"
        />
      ) : art ? (
        <StillBlur
          key={art}
          src={art}
          blur={YEAR_STORY_ART_BLUR_PX}
          className="absolute inset-0 -z-10 size-full opacity-45 duration-700 animate-in fade-in motion-reduce:animate-none"
        />
      ) : (
        <div aria-hidden="true" className="absolute inset-0 -z-10" style={{ background: tintWash(tint) }} />
      )}
      {/* A step changes the card while the focus stays on its button, so the chapter is said. */}
      <p role="status" className="sr-only">
        {`${chapterTitle(chapter, props.story)}, chapter ${position + 1} of ${count}`}
      </p>
      {/* Art shows at the top and fades into the card where the words sit. */}
      <div
        aria-hidden="true"
        className="absolute inset-0 -z-10"
        style={{
          background:
            "linear-gradient(to bottom, color-mix(in oklab, var(--surface) 35%, transparent) 0%, transparent 22%, color-mix(in oklab, var(--surface) 80%, transparent) 50%, var(--surface) 74%)",
        }}
      />
      {/* On a touch screen the bars only show where the story is, too close to tap apart. The list of chapters moves it. */}
      <div
        className="flex gap-1 px-3.5 pt-3 pointer-coarse:pointer-events-none"
        data-layout-allow="small-target -- on a touch screen the bars only show where the story is, and the list of chapters beside the card moves it"
      >
        {Array.from({ length: count }, (_, step) => (
          <button
            key={step}
            type="button"
            aria-label={`Chapter ${step + 1}`}
            aria-current={step === position ? "step" : undefined}
            onClick={() => onPick(step)}
            className="group flex h-3 flex-1 items-center focus-visible:outline-none"
          >
            <span
              className={cn(
                "h-[3px] w-full rounded-full transition-colors group-focus-visible:ring-2 group-focus-visible:ring-accent/60",
                step <= position ? "bg-text/85" : "bg-glint/20 group-hover:bg-glint/35",
              )}
            />
          </button>
        ))}
      </div>
      <div className="flex items-center justify-between px-5 pt-2.5 text-control text-soft">
        <span className="flex items-center gap-1.5 text-accent">
          <LogoMark className="size-4" />
          <span
            className="font-wordmark text-[14px] leading-none"
            data-layout-allow="tiny-text -- the wordmark keeps the size of the shared picture"
          >
            Vaultime
          </span>
        </span>
        <span className="tabular-nums">{props.story.year}</span>
      </div>
      <div
        key={chapter}
        className="mt-auto px-6 pb-7 duration-500 animate-in fade-in slide-in-from-bottom-2 motion-reduce:animate-none"
      >
        <Chapter chapter={chapter} {...props} />
      </div>
    </article>
  );
}

function Chapter({ chapter, ...props }: ChapterProps & { chapter: YearChapter }) {
  switch (chapter) {
    case "numbers":
      return <NumbersChapter {...props} />;
    case "game":
      return <GameChapter {...props} />;
    case "top":
      return <TopChapter {...props} />;
    case "longest":
      return <LongestChapter {...props} />;
    case "week":
      return <WeekChapter {...props} />;
    case "rhythm":
      return <RhythmChapter {...props} />;
    case "launchers":
      return <LaunchersChapter {...props} />;
    case "finished":
      return <FinishedChapter {...props} />;
  }
}

function NumbersChapter({ story, animate }: ChapterProps) {
  return (
    <>
      <Eyebrow>Your year in numbers</Eyebrow>
      <Big value={story.playedMs} animate={animate} />
      {/* As a picture of a fixed shape, a narrow card draws its caption smaller rather than wrap it. */}
      <p className="font-prose mt-1 text-[max(var(--text-fine),min(var(--text-base),7.5cqw))] text-soft">with a game running</p>
      <Facts
        facts={[
          ["Days played", String(story.daysPlayed)],
          ["Sessions", String(story.sessionsCount)],
          ["Games", String(story.gamesCount)],
          ["Best streak", plural(story.longestStreakDays, "day")],
        ]}
        columns={2}
      />
    </>
  );
}

function GameChapter({ story, game, animate }: ChapterProps) {
  const top = story.game;
  const summary = top ? game(top.gameId) : undefined;
  if (!top || !summary) return null;
  return (
    <>
      <Eyebrow color={summary.tint.ink}>Your game of the year</Eyebrow>
      <Title>{summary.game.title}</Title>
      <Big value={top.activeMs} animate={animate} />
      <p className="font-prose mt-1 text-base leading-snug text-pretty text-soft">
        on {countWords(top.days, "day")}, {shareWords(top.share)} of your active play
      </p>
      <Facts
        facts={[
          // A game whose sessions this year all began the year before has no longest one.
          ...(top.longestSessionMs > 0
            ? [["Longest", formatHoursMinutes(top.longestSessionMs)] as [string, string]]
            : []),
          ["Runtime", formatHoursShort(top.runtimeMs)],
          ["Best month", formatDate(new Date(story.year, top.bestMonth, 1), { month: "long" })],
        ]}
        columns={top.longestSessionMs > 0 ? 3 : 2}
      />
    </>
  );
}

function TopChapter({ story, game, cover }: ChapterProps) {
  const most = story.top[0]?.activeMs ?? 1;
  return (
    <>
      <Eyebrow>{chapterTitle("top", story)}</Eyebrow>
      <ol className="mt-4 flex flex-col gap-3">
        {story.top.map((entry) => {
          const summary = game(entry.gameId);
          if (!summary) return null;
          return (
            <li key={entry.gameId} className="flex items-center gap-3">
              <span className="w-3 shrink-0 text-xs text-faint tabular-nums">{entry.place}</span>
              <Cover
                title={summary.game.title}
                src={cover(entry.gameId)}
                variant="tile"
                className="h-[42px] w-[29px] rounded-[4px] text-[8px]"
              />
              <div className="min-w-0 flex-1">
                <div className="flex items-baseline justify-between gap-2">
                  <span className="truncate text-sm font-medium">{summary.game.title}</span>
                  <span className="shrink-0 text-ui text-soft tabular-nums">
                    {formatHoursShort(entry.activeMs)}
                  </span>
                </div>
                <div className="mt-1.5 h-[3px] rounded-full bg-glint/10">
                  <div
                    className="h-full rounded-full"
                    style={{ width: `${(entry.activeMs / most) * 100}%`, background: summary.tint.ink }}
                  />
                </div>
              </div>
            </li>
          );
        })}
      </ol>
    </>
  );
}

function LongestChapter({ story, game, animate }: ChapterProps) {
  const longest = story.longest;
  const summary = longest ? game(longest.gameId) : undefined;
  if (!longest || !summary) return null;
  return (
    <>
      <Eyebrow color={summary.tint.ink}>{chapterTitle("longest", story)}</Eyebrow>
      <Title>{summary.game.title}</Title>
      <Big value={longest.runtimeMs} animate={animate} format={formatHoursMinutes} />
      <p className="mt-2 text-sm leading-snug text-soft">
        {formatDate(longest.start, { weekday: "long", day: "numeric", month: "long" })},{" "}
        <span className="font-mono text-ui">{formatClockTime(longest.start)}</span> to{" "}
        {longest.end ? <span className="font-mono text-ui">{formatClockTime(longest.end)}</span> : "now"}
      </p>
      {longest.runtimeMs > 0 && (
        <p className="mt-1 text-ui text-faint">
          {percentOf(longest.activeMs, longest.runtimeMs)} % of it active
        </p>
      )}
    </>
  );
}

/** The week by its Monday, or by the days of the year it counts where it crosses into another. */
function weekTitle(start: Date, year: number): string {
  const end = startOfDay(start, DAYS_PER_WEEK - 1);
  if (start.getFullYear() === year && end.getFullYear() === year) return `Week of ${formatDayAndMonth(start)}`;
  const first = start.getFullYear() < year ? new Date(year, 0, 1) : start;
  const last = end.getFullYear() > year ? new Date(year, 11, 31) : end;
  return first.getTime() === last.getTime() ? formatDayAndMonth(first) : formatDayRange(first, last);
}

function WeekChapter({ story, game, cover, animate }: ChapterProps) {
  const week = story.week;
  if (!week) return null;
  return (
    <>
      <Eyebrow>The week you could not stop</Eyebrow>
      <Title>{weekTitle(week.start, story.year)}</Title>
      <Big value={week.playedMs} animate={animate} />
      <p className="font-prose mt-1 text-base text-soft">
        {week.daysPlayed >= DAYS_PER_WEEK ? "on every day of it" : `on ${countWords(week.daysPlayed, "day")}`}
      </p>
      <ul className="mt-4 flex flex-col gap-2.5 border-t border-glint/10 pt-4">
        {week.games.map((entry) => {
          const summary = game(entry.gameId);
          if (!summary) return null;
          return (
            <li key={entry.gameId} className="flex items-center gap-2.5">
              <Cover
                title={summary.game.title}
                src={cover(entry.gameId)}
                variant="tile"
                className="h-8 w-[22px] rounded-[3px] text-[7px]"
              />
              <span className="min-w-0 flex-1 truncate text-sm">{summary.game.title}</span>
              <span className="shrink-0 text-ui text-soft tabular-nums">{formatHoursShort(entry.activeMs)}</span>
            </li>
          );
        })}
      </ul>
    </>
  );
}

function RhythmChapter({ story, stats }: ChapterProps) {
  const rhythm = rhythmSentence(stats.weekClock);
  const most = Math.max(...story.hours);
  const peak = story.hours.indexOf(most);
  return (
    <>
      <Eyebrow>When you play</Eyebrow>
      {rhythm && (
        <p className="font-prose mt-1.5 text-story leading-snug text-pretty">
          <PhraseText phrase={rhythm} />
        </p>
      )}
      <div aria-hidden="true" className="mt-5 flex h-24 items-end gap-[2px]">
        {story.hours.map((ms, hour) => (
          <div
            key={hour}
            className={cn("flex-1 rounded-t-[2px]", hour === peak ? "bg-accent" : "bg-glint/22")}
            style={{ height: `${Math.max(CHART_MIN_BAR_PERCENT, (ms / most) * 100)}%` }}
          />
        ))}
      </div>
      <div aria-hidden="true" className="mt-1.5 flex justify-between font-mono text-tick text-faint">
        {Array.from({ length: HOURS_PER_DAY / JOURNAL_TICK_HOURS + 1 }, (_, tick) => (
          <span key={tick}>{String(tick * JOURNAL_TICK_HOURS).padStart(2, "0")}</span>
        ))}
      </div>
      <p className="mt-3 text-ui text-soft">
        Most often around <span className="font-mono">{formatClockTime(new Date(story.year, 0, 1, peak))}</span>
      </p>
    </>
  );
}

function LaunchersChapter({ story }: ChapterProps) {
  const [first] = story.launchers;
  if (!first) return null;
  // All of it only where its part is all of the time played.
  const lead = `${capitalize(shareWords(first.share))} of it ${launcherWhere(first.launcher)}.`;
  return (
    <>
      <Eyebrow>Where your hours came from</Eyebrow>
      <p className="font-prose mt-1.5 text-story leading-snug text-pretty">{lead}</p>
      <ul className="mt-5 flex flex-col gap-3">
        {story.launchers.map((entry) => (
          <li key={entry.launcher}>
            <div className="flex items-center gap-2.5 text-sm">
              <LauncherMark launcher={entry.launcher} className="size-[15px] shrink-0 text-soft" />
              <span className="min-w-0 flex-1 truncate">{launcherTitle(entry.launcher)}</span>
              <span className="shrink-0 text-ui text-soft tabular-nums">{percentOf(entry.share, 1)} %</span>
            </div>
            <div className="mt-1.5 h-[3px] rounded-full bg-glint/10">
              <div className="h-full rounded-full bg-accent" style={{ width: `${entry.share * 100}%` }} />
            </div>
          </li>
        ))}
      </ul>
    </>
  );
}

function FinishedChapter({ story, game, cover }: ChapterProps) {
  const shown = story.finished.slice(0, YEAR_STORY_FINISHED_COVERS);
  const more = story.finished.length - shown.length;
  return (
    <>
      <Eyebrow>Finished this year</Eyebrow>
      <p className="font-prose mt-1.5 text-story leading-snug">
        {capitalize(countWords(story.finished.length, "game"))} seen through to the end.
      </p>
      <ul className="mt-4 grid grid-cols-3 gap-2.5">
        {shown.map((entry) => {
          const summary = game(entry.gameId);
          if (!summary) return null;
          return (
            <li key={entry.gameId} className="min-w-0">
              <Cover
                title={summary.game.title}
                src={cover(entry.gameId)}
                variant="tile"
                className="aspect-[2/3] w-full rounded-[5px] text-[9px]"
              />
              <div className="mt-1 truncate text-meta text-faint">
                {formatDate(entry.at, { day: "numeric", month: "short" })}
              </div>
            </li>
          );
        })}
      </ul>
      {more > 0 && <p className="mt-2 text-control text-faint">and {countWords(more, "more game")}</p>}
    </>
  );
}

function Eyebrow({ color, children }: { color?: string; children: ReactNode }) {
  return (
    <p className={cn("text-ui font-medium", !color && "text-accent-hover")} style={color ? { color } : undefined}>
      {children}
    </p>
  );
}

function Title({ children }: { children: ReactNode }) {
  // Shrinks with the card, so a long one-word title still fits in small windows.
  return <h2 className="font-display mt-1 text-[clamp(20px,10.5cqw,28px)] leading-[1.05] text-balance">{children}</h2>;
}

/** The chapter's number, counted up from zero the first time it shows, the units smaller. */
function Big({
  value,
  animate,
  format = formatHoursShort,
}: {
  value: number;
  animate: boolean;
  format?: (ms: number) => string;
}) {
  const shown = useCountUp(value, animate);
  return (
    // Its lines are tighter than its font, so it keeps that much more room from the line above.
    <div className="mt-2 text-[60px] leading-[1.05] font-semibold tracking-[-0.02em] tabular-nums">
      {/* A screen reader reads the number it lands on, not a frame of the count. */}
      <span aria-hidden="true">
        <Figures text={format(shown)} />
      </span>
      <span className="sr-only">{format(value)}</span>
    </div>
  );
}

function Facts({ facts, columns }: { facts: [label: string, value: string][]; columns: 2 | 3 }) {
  return (
    <dl
      className={cn(
        "mt-5 grid gap-x-4 gap-y-3 border-t border-glint/10 pt-4",
        // A card made small by a low window keeps three facts readable on two rows.
        columns === 2 ? "grid-cols-2" : "grid-cols-2 @xs:grid-cols-3",
      )}
    >
      {facts.map(([label, value]) => (
        <div key={label} className="min-w-0">
          <dt className="truncate text-xs text-faint">{label}</dt>
          <dd className="mt-0.5 truncate text-lead font-semibold tabular-nums">
            {/^\d/.test(value) ? <Figures text={value} /> : value}
          </dd>
        </div>
      ))}
    </dl>
  );
}

/** `value`, counted up from zero once when `animate` is on, unless motion is turned down. */
function useCountUp(value: number, animate: boolean): number {
  const [still] = useState(() => !animate || window.matchMedia?.("(prefers-reduced-motion: reduce)").matches);
  const [progress, setProgress] = useState(still ? 1 : 0);
  useEffect(() => {
    if (still) return;
    let frame = 0;
    const start = performance.now();
    const step = (time: number) => {
      // A frame may carry a time from just before the start.
      const next = Math.min(1, Math.max(0, (time - start) / YEAR_STORY_COUNT_UP_MS));
      setProgress(next);
      if (next < 1) frame = requestAnimationFrame(step);
    };
    frame = requestAnimationFrame(step);
    return () => cancelAnimationFrame(frame);
  }, [still]);
  // Eases out, so the number slows as it lands.
  return value * (1 - (1 - progress) ** 3);
}
