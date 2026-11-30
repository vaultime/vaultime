// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useRef } from "react";
import { Link, useLocation } from "react-router";
import { CloudSessionContext, type CloudSessionContextValue } from "@/features/cloud/cloud-context";
import { AppBar } from "@/features/shell/AppBar";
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

/** The compact shell around that page, without the rest of the app. */
export function CompactFrame({
  onReselect = () => {},
  onSearch = () => {},
  cloud = false,
}: {
  onReselect?: () => void;
  onSearch?: () => void;
  cloud?: boolean;
}) {
  const scroller = useRef<HTMLElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  useTabPlaces();
  return (
    <CloudSessionContext.Provider value={{ enabled: cloud } as CloudSessionContextValue}>
      <main ref={scroller}>
        <AppBar scrolled={false} scroller={scroller} bar={bar} onSearch={onSearch} />
        <Page />
      </main>
      <TabBar onReselect={onReselect} />
    </CloudSessionContext.Provider>
  );
}
