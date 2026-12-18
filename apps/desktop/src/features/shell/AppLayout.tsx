// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, useRef, useState } from "react";
import { Outlet, useLocation, useNavigate, useSearchParams } from "react-router";
import { Backdrop } from "@/features/appearance/Backdrop";
import { useShowGameInFront } from "@/features/appearance/game-in-front";
import { AddedGamesDialog } from "@/features/library/components/AddedGamesDialog";
import { DiscoverGamesDialog } from "@/features/library/components/DiscoverGamesDialog";
import { useLibrary } from "@/features/library/library-context";
import { useFoundGames } from "@/features/library/use-found-games";
import { UsageReads } from "@/features/phone/UsageReads";
import { WhatsNewBanner } from "@/features/updates/WhatsNewBanner";
import { PAGE_ID } from "@/lib/anchors";
import { OPEN_SETTINGS_EVENT } from "@/lib/constants";
import { requestFind } from "@/lib/find";
import { otherDialogOpen } from "@/lib/found-games";
import { CAN, listen, MAC, PHONE } from "@/lib/platform";
import { cn } from "@/lib/utils";
import { useWindowClass } from "@/lib/window-class";
import { AppBar } from "./AppBar";
import { CommandPalette } from "./CommandPalette";
import { useTabPlaces } from "./history";
import { CompactTimerBar, LiveBar } from "./LiveBar";
import { NarrowRail } from "./NarrowRail";
import { PLACES, TABS, type Place } from "./places";
import { Rail } from "./Rail";
import { ScrollPlaces } from "./ScrollPlaces";
import { commandHeld, dialogOpen, historyStepOf, keyIsTaken, opensShortcuts, placeOf } from "./shortcuts";
import { ShortcutsDialog } from "./ShortcutsDialog";
import { useGoToTab } from "./tab-link";
import { TabBar } from "./TabBar";
import { TopBar } from "./TopBar";
import { UpdateBanner } from "./UpdateBanner";

/** Tells the look which games are in front, apart from the shell, which a slider drag then leaves alone. */
function GameInFrontReporter() {
  useShowGameInFront();
  return null;
}

/**
 * The shell of every page. A desktop window and a wide Android window have
 * the rail, the top bar and the live bar. A medium window, as a tablet held
 * upright, has the narrow rail beside the top bar. A compact window has an
 * app bar over the page and tabs at its foot. The page and its scroller keep
 * their place in each, so a window that crosses a line keeps the page, its
 * scroll and what was typed in it. The rail lists Home, Journal and Stats,
 * the library, the games played last, and Cloud and Settings at its foot,
 * and a bar over the page holds back, forward and the search that opens the
 * Ctrl+K palette. A phone sees no game run, so its read status says up to
 * when the usage history is counted, and its live bar only times play away
 * (`CompactTimerBar`).
 */
export function AppLayout() {
  const [paletteOpen, setPaletteOpen] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const scroller = useRef<HTMLElement>(null);
  const bar = useRef<HTMLDivElement>(null);
  const windowClass = useWindowClass();
  const compact = windowClass === "compact";
  useTabPlaces();
  const [searchParams, setSearchParams] = useSearchParams();
  const navigate = useNavigate();
  const location = useLocation();
  const { refresh } = useLibrary();
  const { found, dismiss } = useFoundGames(otherDialogOpen(searchParams, paletteOpen));
  // A look's offer comes first, the games looks added once it closes.
  const offered = found && found.games.length > 0 ? found : null;
  const added = found && !offered && found.added.length > 0 ? found.added : null;
  // In the address, as the palette opens it, and in place of the page, so it leaves no step in the history.
  const shortcutsOpen = searchParams.get("shortcuts") === "1";
  const setShortcutsOpen = (open: boolean) =>
    setSearchParams(
      (current) => {
        const next = new URLSearchParams(current);
        if (open) next.set("shortcuts", "1");
        else next.delete("shortcuts");
        return next;
      },
      { replace: true },
    );

  const goToTab = useGoToTab(() => scroller.current?.scrollTo({ top: 0 }));
  // Where tabs lead to their pages, as in the tabs, the narrow rail and the rail of a phone, so do their keys.
  const tabsLead = windowClass !== "expanded" || PHONE;

  const openPlace = (place: Place) => {
    if (tabsLead && TABS.some((tab) => tab.place === place.id)) goToTab(place.to);
    else if (`${location.pathname}${location.search}` !== place.to) void navigate(place.to);
  };

  // The places, the list of shortcuts and the history steps of a Mac,
  // which leave fields, menus and dialogs their keys.
  const onShortcut = useEffectEvent((event: KeyboardEvent) => {
    const step = historyStepOf(event);
    if (step !== 0 && !keyIsTaken(event)) {
      event.preventDefault();
      void navigate(step);
      return;
    }
    const place = CAN.openPlacesByKey ? PLACES.find((each) => each.id === placeOf(event)) : undefined;
    if ((!place && !opensShortcuts(event)) || keyIsTaken(event)) return;
    event.preventDefault();
    if (place) openPlace(place);
    else setShortcutsOpen(true);
  });

  // Settings in the app menu of a Mac, for which the core shows the window.
  // Its key works from fields and the palette too, which then gives way,
  // but waits for any other dialog, so what was typed there stays.
  const onOpenSettings = useEffectEvent(() => {
    const settings = PLACES.find((each) => each.id === "page-settings");
    if (!settings || dialogOpen()) return;
    setPaletteOpen(false);
    openPlace(settings);
  });
  useEffect(() => {
    if (!MAC) return;
    const stop = listen(OPEN_SETTINGS_EVENT, () => onOpenSettings());
    return () => {
      stop.then((unlisten) => unlisten()).catch(() => {});
    };
  }, []);

  useEffect(() => {
    function onKeyDown(event: KeyboardEvent) {
      onShortcut(event);
      if (!commandHeld(event) || event.altKey || event.shiftKey) return;
      const key = event.key.toLowerCase();
      if (key === "k") {
        event.preventDefault();
        setPaletteOpen((open) => !open);
      } else if (key === "f") {
        // The page's own search, or the palette where a page has none.
        event.preventDefault();
        if (!requestFind()) setPaletteOpen(true);
      }
    }
    window.addEventListener("keydown", onKeyDown);
    return () => window.removeEventListener("keydown", onKeyDown);
  }, []);

  return (
    <div
      className={cn(
        // The foot takes a row of its own only when there is one, as a phone often shows no live bar.
        "relative isolate grid h-screen grid-rows-[minmax(0,1fr)] overflow-hidden bg-window text-text",
        compact
          ? "grid-cols-[minmax(0,1fr)] [--gutter:1rem] [--strip-bleed:var(--gutter)] [--top-bar:calc(56px+var(--inset-top,0px))]"
          : windowClass === "medium"
            ? "grid-cols-[auto_minmax(0,1fr)] gap-2 p-2"
            : "grid-cols-[248px_minmax(0,1fr)] gap-2 p-2 2xl:grid-cols-[272px_minmax(0,1fr)]",
      )}
    >
      <Backdrop />
      <GameInFrontReporter />
      {PHONE && <UsageReads />}
      {windowClass === "medium" ? (
        <NarrowRail onReselect={() => scroller.current?.scrollTo({ top: 0 })} />
      ) : (
        windowClass === "expanded" && <Rail onReselect={() => scroller.current?.scrollTo({ top: 0 })} />
      )}
      <div className={cn("flex min-h-0 flex-col", !compact && "panel")}>
        {/* Above the scroller, where a tinted header reaching up under the top bar cannot cover it. */}
        <UpdateBanner />
        <WhatsNewBanner />
        {/* Relative, so hidden inputs and other positioned content stay inside the
            scroller. Outside it they stretch the shell, and focusing one scrolls
            the whole app up. The scrollbar keeps its room on a page too short to
            scroll, or one still read, so nothing moves sideways between pages. */}
        <main
          ref={scroller}
          id={PAGE_ID}
          // Takes the focus from a banner that goes, but is no stop of Tab.
          tabIndex={-1}
          className="relative min-h-0 flex-1 overflow-y-auto outline-none [scrollbar-gutter:stable]"
          onScroll={(event) => setScrolled(event.currentTarget.scrollTop > 0)}
        >
          {compact ? (
            <AppBar scrolled={scrolled} scroller={scroller} bar={bar} onSearch={() => setPaletteOpen(true)} />
          ) : (
            <TopBar scrolled={scrolled} onSearch={() => setPaletteOpen(true)} />
          )}
          <ScrollPlaces scroller={scroller} />
          <Outlet />
        </main>
      </div>
      {compact && <CompactTimerBar />}
      {compact ? <TabBar onReselect={() => scroller.current?.scrollTo({ top: 0 })} /> : <LiveBar />}
      <ShortcutsDialog open={shortcutsOpen} onOpenChange={setShortcutsOpen} />
      <CommandPalette
        open={paletteOpen}
        onOpenChange={setPaletteOpen}
        fullScreen={compact}
        listLaunchers={windowClass !== "expanded"}
      />
      <DiscoverGamesDialog
        open={offered !== null}
        found={offered}
        onOpenChange={(open) => {
          if (!open) dismiss();
        }}
        onImported={() => void refresh()}
      />
      <AddedGamesDialog added={added} onClose={dismiss} onChanged={() => void refresh()} />
    </div>
  );
}
