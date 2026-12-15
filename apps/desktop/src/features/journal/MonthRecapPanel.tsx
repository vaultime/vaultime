// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useMemo, useState, type ReactNode } from "react";
import { Link } from "react-router";
import { ArrowRight, Share, X } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Cover } from "@/components/media/Cover";
import { PhraseText } from "@/components/media/PhraseText";
import { StillBlur } from "@/components/media/StillBlur";
import { Button } from "@/components/ui/button";
import { useLibrary } from "@/features/library/library-context";
import { SETTINGS_UNREAD, useSettings } from "@/features/settings/settings-context";
import { ShareDialog } from "@/features/stats/ShareDialog";
import {
  HEADER_ART_BLUR_PX,
  HEADER_ART_SATURATION,
  MONTH_RECAP_FACT_COVERS,
  MONTH_RECAP_MIN_PLAYED_MS,
} from "@/lib/constants";
import { BRAND_TINT, tintWash } from "@/lib/game-tint";
import { monthName, monthRecap, monthSentence } from "@/lib/month-recap";
import { CAN } from "@/lib/platform";
import { SETTINGS } from "@/lib/settings";
import { monthKey, parseMonthKey, type MonthStats } from "@/lib/stats";
import { formatDate, formatHoursMinutes } from "@/lib/time";
import { cn, describeError } from "@/lib/utils";
import { countWords, gameName } from "@/lib/words";

/**
 * The month a recap tells of, read with the week under it, by its key like
 * "2026-11", with the clock of the read, so the panel holds still while the
 * page stays open, or why it could not be read.
 */
export type MonthRecapRead = { key: string; stats: MonthStats; now: Date } | { key: string; error: string };

/**
 * The month before, told in a few lines at the top of the journal on the
 * first days of a month, until the player puts it away on this device.
 * Nothing for a month with little play. The journal reads the month again
 * with the week whenever the sessions change, so play a phone or a merge
 * brings late shows.
 */
export function MonthRecapPanel({
  read,
  onTryAgain,
  onPutAway,
}: {
  read: MonthRecapRead;
  /** Reads the month again, with the week. */
  onTryAgain: () => void;
  /** Called once the month is put away, which the journal then no longer reads. */
  onPutAway: () => void;
}) {
  const { save, read: settingsRead } = useSettings();
  const { key } = read;
  // Why putting it away failed, with the month it was tried on.
  const [putAwayError, setPutAwayError] = useState<{ key: string; text: string } | null>(null);

  if ("error" in read) {
    const asked = parseMonthKey(key);
    return (
      <Notice tone="warning" className="mt-6">
        <span>
          Your {asked && monthName(asked.year, asked.month)} could not be read: {read.error}
        </span>
        <Button variant="outline" size="sm" onClick={onTryAgain}>
          Try again
        </Button>
      </Notice>
    );
  }
  if (read.stats.playedMs < MONTH_RECAP_MIN_PLAYED_MS) return null;
  const name = monthName(read.stats.year, read.stats.month, read.now);
  return (
    <Recap
      stats={read.stats}
      now={read.now}
      putAwayError={putAwayError?.key === key ? putAwayError.text : null}
      onPutAway={() => {
        // Settings that did not read take no save, which says why on its own.
        if (!settingsRead) {
          setPutAwayError({ key, text: `Your ${name} stays: ${SETTINGS_UNREAD}` });
          return;
        }
        save(SETTINGS.monthRecapPutAway, key).then(
          () => {
            setPutAwayError(null);
            onPutAway();
          },
          (error: unknown) =>
            setPutAwayError({ key, text: `Vaultime could not put your ${name} away: ${describeError(error)}` }),
        );
      }}
    />
  );
}

/** A fact of the month: a title, a value and a note, with the covers of the games it names. */
interface Fact {
  label: string;
  value: ReactNode;
  note: ReactNode;
  covers?: string[];
}

function Recap({
  stats,
  now,
  putAwayError,
  onPutAway,
}: {
  stats: MonthStats;
  now: Date;
  putAwayError: string | null;
  onPutAway: () => void;
}) {
  const { summaries, covers, statusChanges } = useLibrary();
  const [sharing, setSharing] = useState(false);
  const byGame = useMemo(() => new Map(summaries.map((summary) => [summary.game.id, summary])), [summaries]);
  const recap = monthRecap({
    stats,
    statusChanges,
    // Hidden games count in the hours but are never named.
    named: (gameId) => byGame.get(gameId)?.game.is_hidden === false,
    now,
  });
  const name = monthName(recap.year, recap.month, now);
  const titleOf = (gameId: string) => gameName(byGame.get(gameId)?.game.title);
  const coverOf = (gameId: string) => covers[gameId] ?? null;
  const top = recap.game ? byGame.get(recap.game.gameId) : undefined;
  const headingId = `month-recap-${monthKey(recap.year, recap.month)}`;
  const shortDay = (at: Date) => formatDate(at, { day: "numeric", month: "short" });
  const titles = (games: { gameId: string }[]) => games.map((each) => titleOf(each.gameId).start).join(", ");

  // Up to four, named as the stats page names them.
  const facts: Fact[] = [];
  if (recap.longest) {
    facts.push({
      label: "Longest session",
      value: formatHoursMinutes(recap.longest.runtimeMs),
      note: (
        <>
          {titleOf(recap.longest.gameId).start},{" "}
          {/* The day breaks as a whole. */}
          <span className="whitespace-nowrap">
            {formatDate(recap.longest.start, { weekday: "short", day: "numeric", month: "short" })}
          </span>
        </>
      ),
      covers: [recap.longest.gameId],
    });
  }
  if (recap.newGames.length > 0) {
    facts.push({
      label: "New in your journal",
      value: titles(recap.newGames),
      note: `Since ${recap.newGames.map((each) => shortDay(each.at)).join(", ")}`,
      covers: recap.newGames.map((each) => each.gameId),
    });
  }
  if (recap.finished.length > 0) {
    facts.push({
      label: "Finished",
      value: titles(recap.finished),
      note: `On ${recap.finished.map((each) => shortDay(each.at)).join(", ")}`,
      covers: recap.finished.map((each) => each.gameId),
    });
  }
  facts.push({
    label: "Days played",
    value: `${recap.daysPlayed} of ${recap.daysOfMonth}`,
    note: `across ${countWords(recap.gamesCount, "game")}`,
  });

  return (
    <section
      aria-labelledby={headingId}
      className="@container relative isolate mt-6 overflow-hidden rounded-xl ring-1 ring-glint/8 ring-inset"
      style={{ background: tintWash(top?.tint ?? BRAND_TINT) }}
    >
      {top?.art && (
        <>
          <StillBlur
            src={top.art}
            blur={HEADER_ART_BLUR_PX}
            saturation={HEADER_ART_SATURATION}
            className="absolute inset-0 -z-10 size-full opacity-55"
          />
          <span
            aria-hidden="true"
            className="absolute inset-0 -z-[5] bg-[linear-gradient(90deg,color-mix(in_oklab,var(--ink)_82%,transparent),color-mix(in_oklab,var(--ink)_55%,transparent))]"
          />
        </>
      )}
      <div className="flex gap-6 p-6 @max-[34em]:gap-4 @max-[34em]:p-5">
        {recap.game && (
          <Link
            to={`/library/${recap.game.gameId}`}
            className="w-[112px] shrink-0 self-start rounded-md focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none @max-[34em]:hidden"
          >
            <span className="sr-only">{titleOf(recap.game.gameId).start}</span>
            <Cover
              title={titleOf(recap.game.gameId).start}
              src={coverOf(recap.game.gameId)}
              className="aspect-[3/4] w-full p-2.5 text-lg shadow-xl shadow-scrim/40"
            />
          </Link>
        )}
        <div className="min-w-0 flex-1">
          <div className="flex items-start justify-between gap-4">
            <div className="min-w-0">
              <div className="label-small">Your month</div>
              <h2 id={headingId} className="font-display mt-1 text-xl leading-tight">
                Your {name}
              </h2>
            </div>
            <div className="flex shrink-0 items-center gap-2">
              {CAN.shareImages && (
                <Button variant="outline" size="sm" onClick={() => setSharing(true)}>
                  <Share strokeWidth={1.8} />
                  <span>Share</span>
                </Button>
              )}
              <Button
                variant="ghost"
                size="icon-sm"
                aria-label={`Put away your ${name}`}
                title={`Put away your ${name}. It stays in Stats.`}
                onClick={onPutAway}
              >
                <X strokeWidth={1.8} />
              </Button>
            </div>
          </div>
          {putAwayError && (
            <Notice tone="warning" className="mt-3">
              {putAwayError}
            </Notice>
          )}
          <p className="font-prose mt-2.5 max-w-[calc(680px*var(--body-growth))] text-lead leading-[1.45] text-pretty text-soft">
            <PhraseText phrase={monthSentence(recap, titleOf, now)} />
          </p>
          <dl className="mt-5 grid grid-cols-1 gap-x-8 gap-y-4 border-t border-rule pt-4 @min-[24em]:grid-cols-2 @min-[56em]:grid-cols-4">
            {facts.map((fact) => (
              // The covers come last, so the title leads for a screen reader, and stand first by the grid.
              <div
                key={fact.label}
                className={cn("min-w-0", fact.covers && "grid grid-cols-[auto_minmax(0,1fr)] content-start gap-x-3")}
              >
                <dt className={cn("label-small", fact.covers && "col-start-2")}>{fact.label}</dt>
                <dd className={cn("mt-1 text-row text-text tabular-nums", fact.covers && "col-start-2")}>{fact.value}</dd>
                <dd className={cn("text-ui text-faint", fact.covers && "col-start-2")}>{fact.note}</dd>
                {fact.covers && (
                  <dd aria-hidden="true" className="col-start-1 row-span-3 row-start-1 flex -space-x-3">
                    {fact.covers.slice(0, MONTH_RECAP_FACT_COVERS).map((gameId) => (
                      <Cover
                        key={gameId}
                        title={titleOf(gameId).start}
                        src={coverOf(gameId)}
                        variant="tile"
                        className="size-10 text-base ring-2 ring-ink/60"
                      />
                    ))}
                  </dd>
                )}
              </div>
            ))}
          </dl>
          <Link
            to={`/stats?month=${monthKey(recap.year, recap.month)}`}
            className="mt-4 inline-flex min-h-8 items-center gap-1.5 text-ui text-accent transition-colors hover:text-text focus-visible:underline focus-visible:outline-none"
          >
            See {name} in Stats
            <ArrowRight className="size-3.5" strokeWidth={1.8} />
          </Link>
        </div>
      </div>
      {CAN.shareImages && <ShareDialog open={sharing} onOpenChange={setSharing} stats={stats} now={now} />}
    </section>
  );
}
