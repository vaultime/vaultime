// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Link, useLocation } from "react-router";
import { useHistoryPlace, useTabPlaces } from "@/features/shell/history";
import { TabBar } from "@/features/shell/TabBar";

/** A page that names where it is and links across the tabs as the real pages do. */
function Page() {
  const { pathname, search } = useLocation();
  const place = useHistoryPlace();
  return (
    <>
      <h1>{`Page ${pathname}`}</h1>
      <output aria-label="Where">{`${pathname}${search} at ${place}`}</output>
      <Link to="/library/game-2">Open a game</Link>
      <Link to="/library?favorites=1">Open favorites</Link>
      <Link to="/journal?day=2026-11-20">Open a day</Link>
      <Link to="/stats/year">Open the year</Link>
    </>
  );
}

/** The tabs of the compact shell under that page, without the rest of the app. */
export function CompactFrame({ onReselect = () => {} }: { onReselect?: () => void }) {
  useTabPlaces();
  return (
    <>
      <main>
        <Page />
      </main>
      <TabBar onReselect={onReselect} />
    </>
  );
}
