// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { CSSProperties, ReactNode } from "react";
import { MINUTE_MS, PLAY_CARD_GAMES } from "@/lib/constants";
import type { BucketPlay } from "@/lib/play-totals";
import { formatHoursMinutes } from "@/lib/time";
import { CARD_WIDTH_PX, gameTime, type GameLabel } from "./play-card";

/** The card a chart shows beside what the pointer, a tap or the keyboard is on. */
export function ChartCard({ style, children }: { style?: CSSProperties; children: ReactNode }) {
  return (
    <div
      aria-hidden="true"
      data-layout-popup
      style={{ width: CARD_WIDTH_PX, ...style }}
      className="pointer-events-none absolute z-20 rounded-xl border border-hairline bg-surface px-4 py-3 shadow-lg shadow-scrim/40"
    >
      {children}
    </div>
  );
}

/**
 * What was played in a day or a month, each game in its color with its
 * active time. With `playedMs` the card leads with the time played and sums
 * up the games' active and idle time below.
 */
export function PlayCard({
  label,
  play,
  playedMs,
  labelOf,
  hint,
  style,
}: {
  label: string;
  play: BucketPlay | undefined;
  /** Time with a game running, games side by side counted once. */
  playedMs?: number;
  labelOf: (gameId: string) => GameLabel;
  /** A last line, like what a click does. */
  hint?: string;
  style?: CSSProperties;
}) {
  const shown = play?.games.slice(0, PLAY_CARD_GAMES) ?? [];
  const more = (play?.games.length ?? 0) - shown.length;
  return (
    <ChartCard style={style}>
      <div className="text-xs font-medium text-faint">{label}</div>
      {!play || (playedMs ?? play.runtimeMs) <= 0 ? (
        <div className="mt-1.5 text-sm text-soft">Not played</div>
      ) : (
        <>
          <div className="mt-1 text-row tabular-nums">
            {playedMs === undefined
              ? `${formatHoursMinutes(play.activeMs)} active`
              : `${formatHoursMinutes(playedMs)} played`}
          </div>
          <ul className="mt-2.5 flex flex-col gap-1.5">
            {shown.map((game) => {
              const { title, color } = labelOf(game.gameId);
              return (
                <li key={game.gameId} className="flex items-center gap-2.5 text-ui">
                  <span className="size-2 shrink-0 rounded-full" style={{ background: color }} />
                  <span className="min-w-0 flex-1 truncate">{title}</span>
                  <span className="shrink-0 text-xs text-soft tabular-nums">
                    {gameTime(game)}
                  </span>
                </li>
              );
            })}
          </ul>
          {more > 0 && <div className="mt-1.5 text-xs text-faint">and {more} more</div>}
          {playedMs !== undefined ? (
            <div className="mt-2 text-xs text-faint">
              {formatHoursMinutes(play.activeMs)} active
              {play.idleMs >= MINUTE_MS && `, ${formatHoursMinutes(play.idleMs)} idle`}
            </div>
          ) : (
            play.idleMs >= MINUTE_MS && (
              <div className="mt-2 text-xs text-faint">Plus {formatHoursMinutes(play.idleMs)} idle</div>
            )
          )}
        </>
      )}
      {hint && <div className="mt-2.5 border-t border-rule pt-2 text-xs text-faint">{hint}</div>}
    </ChartCard>
  );
}
