// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useMemo, useState } from "react";
import { useNavigate } from "react-router";
import { ErrorLine } from "@/components/layout/ErrorLine";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { useHeldBack } from "@/features/phone/held-back";
import { ReadStatus } from "@/features/phone/ReadStatus";
import { LIVE_TOTALS_REFRESH_MS, RECENT_DAYS } from "@/lib/constants";
import { leftOffByGame, offered, pickUpGames } from "@/lib/pick-up";
import { countsAsPlay, sessionLines } from "@/lib/sessions";
import { PHONE } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { RecentPlay } from "@/lib/types";
import { useRefreshWhile } from "@/lib/use-refresh-while";
import { parseVaultimeDate } from "@/lib/time";
import { describeError } from "@/lib/utils";
import { LibraryHero } from "./components/LibraryHero";
import { SharedPlayLines } from "./components/SharedPlay";
import { RecentStats } from "./components/RecentStats";
import { Shelf } from "./components/Shelf";
import { useLibrary, usePlaying } from "./library-context";

/** The game you play now or last, the last days in numbers and the games to go back to. */
export function HomePage() {
  const { summaries, visible, sessions, folded, before, milestones, notes, today, loaded, error, refresh } = useLibrary();
  const playing = usePlaying();
  const held = useHeldBack();
  const navigate = useNavigate();
  // The dialogs live on All games, so the command palette can open them too.
  const openDiscover = () => void navigate("/library?discover=1");
  const openAdd = () => void navigate("/library?add=1");

  // Read again whenever a session starts or ends, on a new day, while a
  // game runs and on Try again. A failed read says so in place of the numbers.
  const [recent, setRecent] = useState<RecentPlay | null>(null);
  const [recentError, setRecentError] = useState<string | null>(null);
  const [attempt, setAttempt] = useState(0);
  const refreshed = useRefreshWhile(playing.size > 0, LIVE_TOTALS_REFRESH_MS);
  useEffect(() => {
    let cancelled = false;
    api
      .getRecentPlay(RECENT_DAYS)
      .then((next) => {
        if (cancelled) return;
        setRecent(next);
        setRecentError(null);
      })
      .catch((readError) => {
        if (!cancelled) setRecentError(describeError(readError));
      });
    return () => {
      cancelled = true;
    };
  }, [sessions, today, refreshed, attempt]);

  // A phone's play its read holds open comes before the play it ended. A
  // stand-in, which waits for the player to say which game it is, stays out.
  const offeredGames = useMemo(() => visible.filter(offered), [visible]);
  const featured =
    offeredGames.find((summary) => playing.has(summary.game.id)) ??
    held.map((play) => offeredGames.find((summary) => summary.game.id === play.gameId)).find(Boolean) ??
    offeredGames.find((summary) => summary.lastPlayedAt) ??
    null;
  const shelf = pickUpGames(offeredGames, featured?.game.id ?? null);
  // How each game was left, from the journal's lines of play, as the journal words them.
  const leftOff = useMemo(() => {
    const { lines, copiesOf } = sessionLines(sessions, folded, countsAsPlay);
    return leftOffByGame(lines, copiesOf, notes);
  }, [sessions, folded, notes]);

  // Waits for the last days too, so the hero's sentence does not change as it shows.
  if (!loaded || (featured && !recent && !recentError)) return null;

  // Nothing came in, which says nothing about whether there are games.
  if (error && summaries.length === 0) {
    return (
      <div className="px-(--gutter) pt-12">
        <h1 className="font-display text-title">Your library did not load</h1>
        <ErrorLine className="mt-3 max-w-[560px]">{error}</ErrorLine>
        <Button variant="outline" className="mt-6" onClick={() => void refresh()}>
          Try again
        </Button>
      </div>
    );
  }

  return (
    <div className="pb-16">
      {visible.length === 0 ? (
        <LibraryHero kind="welcome" onDiscover={openDiscover} onAdd={openAdd} />
      ) : featured ? (
        <LibraryHero
          kind="game"
          summary={featured}
          playing={
            playing.has(featured.game.id) ? "now" : held.some((play) => play.gameId === featured.game.id) ? "just" : null
          }
          weekRuntimeMs={recent?.games.find((game) => game.game_id === featured.game.id)?.runtime_ms ?? 0}
          marks={milestones[featured.game.id]}
        />
      ) : (
        <LibraryHero kind="unplayed" gameCount={visible.length} onDiscover={openDiscover} onAdd={openAdd} />
      )}

      {error && (
        <ErrorLine className="border-b border-rule px-(--gutter) py-3 text-sm">
          Could not load your library: {error}
        </ErrorLine>
      )}

      {PHONE && <ReadStatus className="border-b border-rule px-(--gutter) py-3" />}
      <SharedPlayLines className="border-b border-rule px-(--gutter) py-3" />

      {featured && recentError ? (
        <div className="border-b border-rule px-(--gutter) py-3">
          <Notice tone="warning">
            <span>
              The past {RECENT_DAYS} days could not be read: {recentError}
            </span>
            <Button variant="outline" size="sm" onClick={() => setAttempt((count) => count + 1)}>
              Try again
            </Button>
          </Notice>
        </div>
      ) : (
        featured && recent && <RecentStats recent={recent} summaries={summaries} />
      )}

      {shelf.length > 0 && (
        <Shelf
          games={shelf}
          playing={playing}
          leftOff={leftOff}
          before={before}
          today={parseVaultimeDate(today)}
          totalCount={visible.length}
          onShowAll={() => void navigate("/library")}
        />
      )}
    </div>
  );
}
