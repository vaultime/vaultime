// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Link } from "react-router";
import { ArrowUpRight, EyeOff, Gamepad2, Square, Timer } from "lucide-react";
import { Cover } from "@/components/media/Cover";
import { Button } from "@/components/ui/button";
import { useAwayTimer } from "@/features/away/away-timer-context";
import {
  useActiveSessions,
  useCurrentSession,
  useCountedAt,
  useLibrary,
  usePlayedToday,
} from "@/features/library/library-context";
import { useHeldBack } from "@/features/phone/held-back";
import { getIntegrityMeta } from "@/lib/integrity";
import {
  LIVE_TICK_MS,
  MAX_TICK_GAP_MS,
  MINUTE_MS,
  SECOND_MS,
  SECONDS_PER_MINUTE,
  USAGE_JOIN_GAP_MS,
} from "@/lib/constants";
import { formatCalendarDay, formatClock, formatClockTime, formatHoursMinutes, parseVaultimeDate } from "@/lib/time";
import { usePageVisible } from "@/lib/use-page-visible";
import type { AwayTimer } from "@/lib/types";
import { cn } from "@/lib/utils";
import { useKeyboardUp } from "@/lib/page-environment";
import { useLowWindow } from "@/lib/window-class";
import { CAN, DEVICE } from "@/lib/platform";
import { capitalize, runningName } from "@/lib/words";

/** "45s", "5m", "1m 30s": the idle time with the seconds Settings may add to the minutes. */
function idleTimeText(seconds: number): string {
  const rest = seconds % SECONDS_PER_MINUTE;
  if (seconds < SECONDS_PER_MINUTE) return `${rest}s`;
  const minutes = formatHoursMinutes((seconds - rest) * SECOND_MS);
  return rest ? `${minutes} ${rest}s` : minutes;
}

/**
 * What a bar shows of a game: its title, cover and wash, or for one the
 * player hid, none of them, so nothing on screen names it.
 */
function useBarGame(gameId: string | undefined) {
  const { games, covers, summaries } = useLibrary();
  const game = games.find((each) => each.id === gameId);
  const name = runningName(game);
  const tint = game && !game.is_hidden ? summaries.find((summary) => summary.game.id === gameId)?.tint : undefined;
  return {
    name,
    title: name ? capitalize(name) : "Unknown game",
    cover: game && !game.is_hidden && gameId ? covers[gameId] : undefined,
    hidden: game?.is_hidden ?? false,
    style: tint ? wash(tint.fill) : undefined,
  };
}

/** The cover of a bar's game, or a plain tile for one the player hid. */
function BarCover({ shown, className }: { shown: ReturnType<typeof useBarGame>; className?: string }) {
  if (shown.hidden) {
    return (
      <span
        className={cn("flex h-12 w-[34px] shrink-0 items-center justify-center rounded-[5px] text-faint ring-1 ring-hairline ring-inset", className)}
      >
        <EyeOff className="size-4" strokeWidth={1.6} />
      </span>
    );
  }
  return <Cover title={shown.title} src={shown.cover} variant="tile" className={cn("h-12 w-[34px] rounded-[5px] text-lg", className)} />;
}

/**
 * The panel at the bottom of every page: the running game, like a music
 * player. It gives its room to the keyboard while that is up.
 */
export function LiveBar() {
  const { games, idleThresholdSeconds, thisDeviceId } = useLibrary();
  const active = useActiveSessions();
  const countedAt = useCountedAt();
  const current = useCurrentSession();
  const { timer, stop } = useAwayTimer();
  const timed = useBarGame(timer?.game_id);
  const shown = useBarGame(current?.game_id);
  const typing = useKeyboardUp();

  // Counted by the core at each poll, as the journal counts the day.
  const todayMs = usePlayedToday();

  if (typing) return null;
  if (!current && timer) return <TimedBar timer={timer} onStop={stop} />;
  // A build that sees no game run shows a timer, or the play its last read holds open.
  if (!current && !CAN.trackLive) return <JustPlayedBar />;
  if (!current) {
    // Games that came with another PC's sessions are not watched here.
    const watched = games.filter(
      (game) => game.executable_path && (!game.origin_device_id || game.origin_device_id === thisDeviceId),
    ).length;
    return (
      <footer aria-label="Live session" className={BAR}>
        <div className={SIDE}>
          <span className="flex h-12 w-[34px] shrink-0 items-center justify-center rounded-[5px] text-faint ring-1 ring-hairline ring-inset">
            <Gamepad2 className="size-4" strokeWidth={1.6} />
          </span>
          <div className="flex min-w-0 flex-col leading-[1.35]">
            <span className="truncate text-nav font-medium">Nothing running</span>
            <span className="truncate text-xs text-faint">Start a game and it shows up here</span>
          </div>
        </div>
        <span className="flex-1 text-center text-control text-faint">
          Today <span className="font-medium text-text tabular-nums">{formatHoursMinutes(todayMs)}</span>
        </span>
        <span className={cn(SIDE, "justify-end text-xs text-faint")}>
          Watching {watched} game{watched === 1 ? "" : "s"}
        </span>
      </footer>
    );
  }

  const title = shown.title;
  // Two installs of one game running at once are one game here.
  const others = new Set(active.map((session) => session.game_id).filter((id) => id !== current.game_id)).size;
  const counted = current.counted_active_ms + current.counted_idle_ms;
  const activeShare = counted > 0 ? current.counted_active_ms / counted : 1;
  const trust = getIntegrityMeta(current.integrity_status).label;
  const startedAt = formatClockTime(parseVaultimeDate(current.started_at_wall));

  return (
    <footer aria-label="Live session" className={BAR} style={shown.style}>
      <div className={SIDE}>
        <BarCover shown={shown} />
        <div className="flex min-w-0 flex-col leading-[1.35]">
          <span className="truncate text-nav font-medium">
            {title}
            {others > 0 && <span className="ml-2 text-xs font-normal text-faint">and {others} more</span>}
          </span>
          <span className="flex items-center gap-2 text-xs text-faint">
            <span className="size-1.5 shrink-0 rounded-full bg-accent ring-3 ring-accent/25" />
            {/* One line, laid out from the trust label, which always shows whole. Where the start
                time does not fit beside it, the time wraps whole onto a second line the box hides,
                a gap below, so it never shows cut off. */}
            <span className="flex h-lh min-w-0 flex-row-reverse flex-wrap justify-end gap-y-2 overflow-hidden">
              <span data-layout-whole className="whitespace-nowrap">
                Since {startedAt}
                <span aria-hidden="true" className="mx-1.5 opacity-60">
                  ·
                </span>
              </span>
              <span data-layout-whole className="order-first whitespace-nowrap">
                {trust}
              </span>
            </span>
          </span>
        </div>
      </div>

      <div className="flex min-w-0 flex-1 flex-col items-center gap-1.5">
        <RunningClock runtimeMs={current.counted_runtime_ms} since={countedAt[current.id]} maxRunOnMs={MAX_TICK_GAP_MS} />
        <div className="flex items-center gap-2.5 text-meta text-faint tabular-nums">
          <span className="whitespace-nowrap">Active {formatHoursMinutes(current.counted_active_ms)}</span>
          <span aria-hidden="true" className="block h-1 w-20 overflow-hidden rounded-full bg-idle lg:w-40 xl:w-60">
            <span className="block h-full rounded-full bg-accent" style={{ width: `${Math.round(activeShare * 100)}%` }} />
          </span>
          <span className="whitespace-nowrap">Idle {formatHoursMinutes(current.counted_idle_ms)}</span>
        </div>
      </div>

      <div className={cn(SIDE, "justify-end gap-2.5 text-xs text-faint")}>
        {timer ? (
          <button
            type="button"
            onClick={stop}
            // Named by what it does, not by the clock inside it.
            aria-label={`Stop the timer for ${timed.name ?? "a game"}`}
            title={`Stop the timer for ${timed.name ?? "a game"}`}
            className="flex min-w-0 items-center gap-2 rounded-lg px-2 py-1.5 text-soft transition-colors hover:bg-raised hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
          >
            <Timer className="size-3.5 shrink-0 text-accent" />
            <span className="hidden truncate xl:inline">{timed.name && capitalize(timed.name)}</span>
            <RunningClock small runtimeMs={0} since={parseVaultimeDate(timer.started_at).getTime()} />
            <Square className="size-2.5 shrink-0" fill="currentColor" />
          </button>
        ) : (
          <span className="hidden truncate xl:inline">
            Idle after{" "}
            {idleTimeText(idleThresholdSeconds)}{" "}
            away
          </span>
        )}
        <GameLink gameId={current.game_id} name={shown.name ?? "the game"} />
      </div>
    </footer>
  );
}

/** The colors of the game being played, washing in from its cover. */
function wash(fill: string) {
  return { backgroundImage: `linear-gradient(90deg, color-mix(in oklab, ${fill} 70%, transparent), transparent 40%)` };
}

/** The bar while only the timer for play away from this PC runs. */
function TimedBar({ timer, onStop }: { timer: AwayTimer; onStop: () => void }) {
  const shown = useBarGame(timer.game_id);
  const started = parseVaultimeDate(timer.started_at);
  // A timer left running overnight names its day too.
  const since =
    started.toDateString() === new Date().toDateString()
      ? formatClockTime(started)
      : `${formatCalendarDay(timer.started_at)}, ${formatClockTime(started)}`;
  return (
    <footer aria-label="Live session" className={BAR} style={shown.style}>
      <div className={SIDE}>
        <BarCover shown={shown} />
        <div className="flex min-w-0 flex-col leading-[1.35]">
          <span className="truncate text-nav font-medium">{shown.title}</span>
          <span className="flex items-center gap-2 text-xs text-faint">
            <Timer className="size-3 shrink-0 text-accent" strokeWidth={2} />
            {/* As in the bar of a session, the start time wraps whole onto a line the box hides. */}
            <span className="flex h-lh min-w-0 flex-wrap gap-y-2 overflow-hidden">
              <span className="min-w-0 truncate">Away from this {DEVICE}</span>
              <span data-layout-whole className="whitespace-nowrap">
                &nbsp;since {since}
              </span>
            </span>
          </span>
        </div>
      </div>
      <div className="flex min-w-0 flex-1 flex-col items-center gap-1.5">
        <RunningClock runtimeMs={0} since={started.getTime()} />
        <span className="text-meta text-faint">Timed by you, saved as Manual</span>
      </div>
      <div className={cn(SIDE, "justify-end")}>
        <Button variant="outline" size="sm" onClick={onStop}>
          <Square className="size-3" fill="currentColor" />
          Stop the timer
        </Button>
      </div>
    </footer>
  );
}

/**
 * The latest game a phone's last read held open, as coming back to it within
 * the gap continues its session, with its title and wash and how many other
 * games wait. Null while nothing waits.
 */
function useJustPlayed() {
  const held = useHeldBack();
  const play = held.at(0);
  const shown = useBarGame(play?.gameId);
  if (!play || !shown.name) return null;
  return { play, shown, others: held.length - 1, style: shown.style };
}

/**
 * The game just played, how long it was in front, until when its session
 * stays open, and its game page. The session line in the journal says why it
 * ends then.
 */
function JustPlayed({ played }: { played: NonNullable<ReturnType<typeof useJustPlayed>> }) {
  const { play: latest, shown, others } = played;
  return (
    <>
      <BarCover shown={shown} className="shrink-0" />
      <div className="flex min-w-0 flex-1 flex-col leading-[1.35]">
        <span className="truncate text-nav font-medium">
          {shown.title}
          {others > 0 && <span className="ml-2 text-xs font-normal text-faint">and {others} more</span>}
        </span>
        {/* Until when the session stays open wraps onto a line of its own where it does not fit beside the play. */}
        <span className="flex flex-wrap gap-x-1 text-xs text-faint">
          <span data-layout-whole className="flex items-center gap-2 whitespace-nowrap">
            <span className="size-1.5 shrink-0 rounded-full bg-accent ring-3 ring-accent/25" />
            <span>
              Just played{" "}
              <span className="font-medium text-text tabular-nums">
                {latest.inFrontMs < MINUTE_MS ? "<1m" : formatHoursMinutes(latest.inFrontMs)}
              </span>
              ,
            </span>
          </span>
          <span>
            session open till{" "}
            <span data-layout-whole className="font-mono whitespace-nowrap">
              {formatClockTime(new Date(latest.untilMs + USAGE_JOIN_GAP_MS))}
            </span>
          </span>
        </span>
      </div>
      <GameLink gameId={latest.gameId} name={shown.name ?? "the game"} />
    </>
  );
}

/** The bar while a phone's last read holds play back, in place of a running session. */
function JustPlayedBar() {
  const played = useJustPlayed();
  if (!played) return null;
  return (
    // Its text grows with the phone's, so the bar keeps a least height.
    <footer aria-label="Live session" className={cn(BAR, "h-auto min-h-[72px] py-3")} style={played.style}>
      <JustPlayed played={played} />
    </footer>
  );
}

/** The arrow to the game page of the game a bar shows, named as the bar names it. */
function GameLink({ gameId, name }: { gameId: string; name: string }) {
  return (
    <Link
      to={`/library/${gameId}`}
      aria-label={`Open ${name}`}
      title={`Open ${name}`}
      className="flex size-8 shrink-0 items-center justify-center rounded-lg text-soft transition-colors hover:bg-raised hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
    >
      <ArrowUpRight className="size-4" strokeWidth={1.8} />
    </Link>
  );
}

/**
 * The live part of the compact shell, over the tabs: a running timer for
 * play away with the way to stop it, or else the play a phone's last read
 * holds open. A phone sees no game run, so this is all it shows live.
 */
export function CompactTimerBar() {
  const { timer } = useAwayTimer();
  const typing = useKeyboardUp();
  if (typing) return null;
  return timer ? <CompactTimer /> : <CompactJustPlayed />;
}

/**
 * The play a phone's last read holds open, over the tabs. A window as low as
 * a phone held across keeps its room for the page, where Home names the game.
 */
function CompactJustPlayed() {
  const played = useJustPlayed();
  const low = useLowWindow();
  if (!played || low) return null;
  return (
    <footer
      aria-label="Live session"
      className="flex min-h-16 items-center gap-3 border-t border-rule bg-window px-(--gutter) py-2"
      style={played.style}
    >
      <JustPlayed played={played} />
    </footer>
  );
}

/** A running timer for play away, over the tabs. */
function CompactTimer() {
  const { timer, stop } = useAwayTimer();
  const shown = useBarGame(timer?.game_id);
  if (!timer) return null;
  return (
    <footer
      aria-label="Live session"
      className="flex min-h-16 items-center gap-3 border-t border-rule bg-window px-(--gutter) py-2"
      style={shown.style}
    >
      <BarCover shown={shown} className="shrink-0" />
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <span className="truncate text-nav font-medium">{shown.title}</span>
        <span className="flex items-center gap-2 text-faint">
          <Timer className="size-3 shrink-0 text-accent" strokeWidth={2} />
          <RunningClock runtimeMs={0} since={parseVaultimeDate(timer.started_at).getTime()} small />
        </span>
      </div>
      <Button variant="outline" size="sm" onClick={stop}>
        <Square className="size-3" fill="currentColor" />
        Stop
      </Button>
    </footer>
  );
}

const BAR = "panel col-span-2 flex h-[72px] items-center gap-[18px] pr-3.5 pl-3";
/** The two ends of the bar, of equal width so the clock sits in the middle. */
const SIDE = "flex w-[230px] min-w-0 shrink-0 items-center gap-3 xl:w-[290px]";

/**
 * The running time, `runtimeMs` as of `since`, ticking every second while the
 * window is seen, so it does not jump every poll. Only the clock draws each second.
 * It runs on at most `maxRunOnMs` past `since`, so a count gone stale, as
 * across a sleep, adds no time the tracker would not count.
 */
function RunningClock({
  runtimeMs,
  since,
  maxRunOnMs = Infinity,
  small,
}: {
  runtimeMs: number;
  since: number;
  maxRunOnMs?: number;
  small?: boolean;
}) {
  const [now, setNow] = useState(() => Date.now());
  const visible = usePageVisible();
  useEffect(() => {
    if (!visible) return;
    const timer = setInterval(() => setNow(Date.now()), LIVE_TICK_MS);
    return () => clearInterval(timer);
  }, [visible]);
  const shownMs = runtimeMs + Math.min(Math.max(0, now - since), maxRunOnMs);
  return (
    <span
      className={cn(
        "font-mono leading-none tabular-nums",
        small ? "text-xs" : "text-story-sm font-medium tracking-wide",
      )}
      role="timer"
      aria-label={`Running for ${formatHoursMinutes(shownMs)}`}
    >
      {formatClock(shownMs)}
    </span>
  );
}
