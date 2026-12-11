// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { useNavigate } from "react-router";
import { ErrorLine } from "@/components/layout/ErrorLine";
import { Button } from "@/components/ui/button";
import { useHeldBack } from "@/features/phone/held-back";
import { ReadStatus } from "@/features/phone/ReadStatus";
import { LIVE_TOTALS_REFRESH_MS, RECENT_DAYS } from "@/lib/constants";
import { PHONE } from "@/lib/platform";
import * as api from "@/lib/tauri";
import type { RecentPlay } from "@/lib/types";
import { useRefreshWhile } from "@/lib/use-refresh-while";
import { LibraryHero } from "./components/LibraryHero";
import { SharedPlayLines } from "./components/SharedPlay";
import { RecentStats } from "./components/RecentStats";
import { Shelf } from "./components/Shelf";
import { useLibrary, usePlaying } from "./library-context";

/** Shown when the core cannot sum up the last days, so the page still opens. */
const NO_RECENT_PLAY: RecentPlay = {
  played_ms: 0,
  runtime_ms: 0,
  active_ms: 0,
  sessions_count: 0,
  days_count: 0,
  games: [],
  longest_session: null,
};

/** The game you play now or last, the last days in numbers and the games to go back to. */
export function HomePage() {
  const { summaries, visible, sessions, today, loaded, error, refresh } = useLibrary();
  const playing = usePlaying();
  const held = useHeldBack();
  const navigate = useNavigate();
  // The dialogs live on All games, so the command palette can open them too.
  const openDiscover = () => void navigate("/library?discover=1");
  const openAdd = () => void navigate("/library?add=1");

  // Read again whenever a session starts or ends, on a new day, and while a game runs.
  const [recent, setRecent] = useState<RecentPlay | null>(null);
  const refreshed = useRefreshWhile(playing.size > 0, LIVE_TOTALS_REFRESH_MS);
  useEffect(() => {
    let cancelled = false;
    api
      .getRecentPlay(RECENT_DAYS)
      .then((next) => {
        if (!cancelled) setRecent(next);
      })
      .catch(() => {
        if (!cancelled) setRecent((current) => current ?? NO_RECENT_PLAY);
      });
    return () => {
      cancelled = true;
    };
  }, [sessions, today, refreshed]);

  // A phone's play its read holds open comes before the play it ended.
  const featured =
    visible.find((summary) => playing.has(summary.game.id)) ??
    held.map((play) => visible.find((summary) => summary.game.id === play.gameId)).find(Boolean) ??
    visible.find((summary) => summary.lastPlayedAt) ??
    null;
  const shelf = visible.filter((summary) => summary.lastPlayedAt && summary !== featured);

  // Waits for the last days too, so the hero's sentence does not change as it shows.
  if (!loaded || (featured && !recent)) return null;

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

      {featured && recent && <RecentStats recent={recent} summaries={summaries} />}

      {shelf.length > 0 && (
        <Shelf games={shelf} playing={playing} totalCount={visible.length} onShowAll={() => void navigate("/library")} />
      )}
    </div>
  );
}
