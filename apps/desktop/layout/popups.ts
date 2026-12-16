// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { Page } from "@playwright/test";

/** A popup of the sample data, opened from its page as a player opens it. */
export interface SamplePopup {
  name: string;
  /** The page it opens on, with any state of the sample data it needs. */
  path: string;
  /** A text of that page, to know it is there. */
  text: string;
  /** The files under src that draw it, so the list stays complete. */
  sources: string[];
  /** Opens it, at each window size again for one placed beside its trigger or the pointer. */
  open: (page: Page) => Promise<void>;
  /** Placed beside what opened it: a menu by its trigger, or a card by the pointer. */
  placed?: "trigger" | "pointer";
  /** Where it shows, when not on both a desktop and a phone. */
  only?: "desktop" | "phone";
}

/** What the probe measures while a dialog or a menu is open: that alone. */
export const POPUP_ROOT = '[role="dialog"][data-open], [role="alertdialog"][data-open], [role="menu"][data-open]';
/** The card a chart shows beside the pointer. */
export const CARD_ROOT = "[data-layout-popup]";

const click = (name: string | RegExp) => async (page: Page) => {
  await page.getByRole("button", { name }).first().click();
};
const last = (name: string | RegExp) => async (page: Page) => {
  await page.getByRole("button", { name }).last().click();
};
// The hover scrolls its target into view as a scroll of its own would, and
// finds it again where the page drew it anew meanwhile, which a scroll alone
// fails on.
const hover = (selector: string, pick: "first" | "last" = "first") => async (page: Page) => {
  await page.locator(selector)[pick]().hover();
};
const none = async () => {};
// Opens a dialog that scans a code and waits for the notice of a camera another app holds.
const heldCamera = async (page: Page) => {
  await click(/^Scan a code$/)(page);
  await page.getByRole("button", { name: "Try again" }).waitFor();
};

const GAME = "/library/game-2";

export const SAMPLE_POPUPS: SamplePopup[] = [
  {
    name: "discover",
    path: "/library",
    text: "All games",
    sources: ["features/library/components/DiscoverGamesDialog.tsx", "features/phone/PhoneGamesDialog.tsx"],
    open: click(/^Discover/),
  },
  {
    name: "discover with found games",
    path: "/library?discover=1&scan=1&same=1",
    // The scan of the sample data ends a moment after the page loads.
    text: "Same game as",
    sources: ["features/library/components/DiscoverGamesDialog.tsx"],
    open: none,
    only: "desktop",
  },
  {
    name: "games a look added",
    path: "/library?autodiscover=added",
    text: "Added to your library",
    sources: ["features/library/components/AddedGamesDialog.tsx"],
    open: none,
    only: "desktop",
  },
  {
    name: "add a game",
    path: "/library",
    text: "All games",
    sources: ["features/library/components/AddGameDialog.tsx"],
    open: click(/Add a game/),
    only: "desktop",
  },
  { name: "group menu", path: "/library", text: "All games", sources: ["features/library/components/GameGrid.tsx"], open: click(/^Group/), placed: "trigger" },
  { name: "sort menu", path: "/library", text: "All games", sources: ["features/library/components/GameGrid.tsx"], open: click(/Last played/), placed: "trigger" },
  {
    name: "options of a game",
    path: "/library",
    text: "All games",
    sources: ["features/library/components/GameGrid.tsx"],
    open: click(/^Options for/),
    placed: "trigger",
  },
  { name: "status", path: GAME, text: "Sessions", sources: ["features/game-details/StatusPicker.tsx"], open: click(/^Finished/), placed: "trigger" },
  { name: "add a session", path: GAME, text: "Sessions", sources: ["features/game-details/AddSessionDialog.tsx"], open: click(/Add a session/) },
  {
    name: "correct a session",
    path: GAME,
    text: "Sessions",
    sources: ["features/sessions/components/CorrectSessionDialog.tsx"],
    open: async (page) => {
      await page.getByRole("button", { name: "Correct the time" }).first().click({ force: true });
    },
  },
  {
    // A Suspicious session of the sample data, whose clock showed its end twice.
    name: "correct a session the clock showed twice",
    path: "/library/game-3",
    text: "Sessions",
    sources: ["features/sessions/components/CorrectSessionDialog.tsx"],
    open: async (page) => {
      await page.getByRole("button", { name: "Correct the time" }).first().click({ force: true });
      await page.getByText(/more than once/).waitFor();
    },
  },
  { name: "edit a game", path: GAME, text: "Sessions", sources: ["features/library/components/EditGameDialog.tsx"], open: click(/^Edit$/) },
  {
    name: "delete a game",
    path: GAME,
    text: "Sessions",
    sources: ["features/library/components/DeleteGameDialog.tsx"],
    open: last(/^Delete/),
  },
  {
    name: "frame the cover",
    path: `${GAME}?cover=adjust`,
    text: "Sessions",
    sources: ["features/game-details/CoverCropDialog.tsx"],
    open: none,
  },
  {
    name: "counts as",
    path: GAME,
    text: "Sessions",
    sources: ["features/library/components/GameLinkPicker.tsx"],
    open: click(/Its own game/),
    placed: "trigger",
  },
  {
    name: "screenshot",
    path: "/journal",
    text: "Journal",
    sources: ["features/journal/ScreenshotViewer.tsx"],
    open: click(/screenshot/i),
  },
  {
    name: "share your year",
    path: "/stats?share=1",
    text: "Longest streak",
    sources: ["features/stats/ShareDialog.tsx"],
    open: none,
  },
  {
    name: "share your month",
    // On a set clock, as the month's page of the sample pages.
    path: "/stats?month=2026-11&clock=2026-12-03T20-30&share=month",
    text: "New in your journal",
    sources: ["features/stats/ShareDialog.tsx"],
    open: none,
  },
  { name: "notices", path: "/settings", text: "Appearance", sources: ["features/settings/NoticesDialog.tsx"], open: click(/Third-party notices/) },
  { name: "what's new", path: "/settings", text: "Appearance", sources: ["features/updates/WhatsNewDialog.tsx"], open: click(/What's new/) },
  {
    name: "earlier playtime",
    path: "/settings",
    text: "Appearance",
    sources: ["features/settings/EarlierPlaytimeSection.tsx"],
    open: click(/Import from Steam/),
    only: "desktop",
  },
  {
    name: "background game",
    path: "/settings",
    text: "Appearance",
    sources: ["features/settings/AppearanceSection.tsx"],
    open: click(/Playing or played last/),
    placed: "trigger",
  },
  {
    name: "a game's art",
    path: "/settings",
    text: "Appearance",
    sources: ["features/settings/AppearanceSection.tsx"],
    // A picture as the background offers the art of a game as that picture.
    open: async (page) => {
      await page.getByRole("radio", { name: "Picture" }).click();
      await click(/Use a game's art/)(page);
    },
    placed: "trigger",
  },
  {
    name: "merge",
    path: "/settings",
    text: "Appearance",
    sources: ["features/settings/MergeDialog.tsx"],
    open: click(/^Pick a folder$/),
    only: "desktop",
  },
  { name: "search", path: "/home?palette=1", text: "Active share", sources: ["features/shell/CommandPalette.tsx"], open: none },
  {
    name: "search in notes",
    path: "/home?palette=1&search=lantern",
    text: "Active share",
    sources: ["features/shell/CommandPalette.tsx"],
    // The sample data types the words once the palette is open.
    open: async (page) => {
      await page.getByRole("option", { name: /, Note$/ }).first().waitFor();
    },
  },
  { name: "keyboard shortcuts", path: "/home?shortcuts=1", text: "Active share", sources: ["features/shell/ShortcutsDialog.tsx"], open: none },
  {
    name: "restore a backup",
    path: "/cloud?cloud=1",
    text: "Cloud",
    sources: ["features/cloud/BackupDialogs.tsx"],
    open: click(/^Restore$/),
  },
  {
    name: "delete a backup",
    path: "/cloud?cloud=1",
    text: "Cloud",
    sources: ["features/cloud/BackupDialogs.tsx"],
    open: click(/^Delete /),
  },
  {
    name: "change the password",
    path: "/cloud?cloud=1&password=open",
    text: "Cloud",
    sources: ["features/cloud/ChangePasswordDialog.tsx"],
    open: none,
  },
  {
    name: "a new recovery key",
    path: "/cloud?cloud=1",
    text: "Cloud",
    sources: ["features/cloud/NewRecoveryKeyDialog.tsx"],
    open: click(/^New recovery key$/),
  },
  {
    name: "delete the account",
    path: "/cloud?cloud=1",
    text: "Cloud",
    sources: ["features/cloud/DeleteAccountDialog.tsx"],
    open: click(/^Delete account$/),
  },
  {
    name: "the recovery key",
    path: "/cloud?cloud=1&recovery=made",
    text: "Cloud",
    sources: ["features/cloud/RecoveryKeyDialog.tsx"],
    open: async (page) => {
      await page.getByRole("button", { name: "Copy" }).first().waitFor();
    },
  },
  {
    name: "the code for a phone",
    path: "/cloud?cloud=1",
    text: "Your devices",
    sources: ["features/cloud/PhoneLinkDialog.tsx"],
    open: async (page) => {
      await click(/^Add a phone$/)(page);
      await click(/^Show the code$/)(page);
      await page.getByRole("img", { name: "Code for your phone" }).waitFor();
    },
    only: "desktop",
  },
  {
    name: "a phone asks to join",
    path: "/cloud?cloud=1&link=asking",
    text: "Your devices",
    sources: ["features/cloud/PhoneLinkDialog.tsx"],
    open: async (page) => {
      await click(/^Add a phone$/)(page);
      await click(/^Show the code$/)(page);
      await page.getByRole("button", { name: "Let it in" }).waitFor();
    },
    only: "desktop",
  },
  {
    name: "scan a code",
    path: "/cloud",
    text: "Join from your computer",
    sources: ["features/cloud/JoinByCode.tsx"],
    open: click(/^Scan a code$/),
    only: "phone",
  },
  {
    name: "the code for a device",
    path: "/settings",
    text: "Devices at home",
    sources: ["features/settings/AddDeviceDialog.tsx"],
    open: async (page) => {
      await click(/^Add a device$/)(page);
      await click(/^Show the code$/)(page);
      await page.getByRole("img", { name: "Code for your device" }).waitFor();
    },
    only: "desktop",
  },
  {
    name: "a device asks to pair",
    path: "/settings?pair=asking",
    text: "Devices at home",
    sources: ["features/settings/AddDeviceDialog.tsx"],
    open: async (page) => {
      await click(/^Add a device$/)(page);
      await click(/^Show the code$/)(page);
      await page.getByRole("button", { name: "Let it pair" }).waitFor();
    },
    only: "desktop",
  },
  {
    name: "the recovery key of the sync folder",
    path: "/settings",
    text: "Sync folder",
    sources: ["features/settings/FolderRecoveryKeyDialog.tsx"],
    open: click(/^Choose$/),
    only: "desktop",
  },
  {
    name: "open the sync folder with its recovery key",
    path: "/settings?sync=1&folderkey=locked",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: click(/^Use the recovery key$/),
    only: "desktop",
  },
  {
    name: "delete the plain backups of a PC in the sync folder",
    path: "/settings?sync=1&plainpc=1",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: click(/^Delete Steam Deck$/),
    only: "desktop",
  },
  {
    name: "change the key of the sync folder",
    path: "/settings?sync=1",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: click(/^Change the key$/),
    only: "desktop",
  },
  {
    name: "a code for another PC of the sync folder",
    path: "/settings?sync=1",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: async (page) => {
      await click(/^Add a PC$/)(page);
      await page.getByText("8FQ2 M9XT RAH4 WP3N ZD8B VC6F EJ1G").waitFor();
    },
    only: "desktop",
  },
  {
    name: "a PC typed the code of the sync folder",
    path: "/settings?sync=1&joincode=asking",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: async (page) => {
      await click(/^Add a PC$/)(page);
      await page.getByRole("button", { name: "Let it in" }).waitFor();
    },
    only: "desktop",
  },
  {
    name: "type a code of the sync folder",
    path: "/settings?sync=1&folderkey=locked",
    text: "Sync folder",
    sources: ["features/settings/OpenFolderDialogs.tsx"],
    open: click(/^Type a code$/),
    only: "desktop",
  },
  {
    name: "pair by a typed code",
    path: "/settings",
    text: "Devices at home",
    sources: ["features/settings/PairWithDialog.tsx"],
    open: click(/^Pair with another/),
    only: "desktop",
  },
  {
    name: "pair with a computer",
    path: "/settings",
    text: "Devices at home",
    sources: ["features/settings/PairWithDialog.tsx"],
    open: click(/^Scan a code$/),
    only: "phone",
  },
  {
    name: "a day of the year",
    path: "/stats",
    text: "Longest streak",
    sources: ["components/charts/YearHeatmap.tsx"],
    // A day that came, as the days around the year and those to come are cells too.
    open: hover('[role="gridcell"][aria-label]:not([aria-disabled="true"])'),
    placed: "pointer",
  },
  {
    name: "a day of a game",
    path: GAME,
    text: "Sessions",
    sources: ["components/charts/PlayBars.tsx"],
    // The newest bar, whose card stands at the right edge.
    open: hover('[role="grid"][aria-label^="Active and idle time"] [role="gridcell"]', "last"),
    placed: "pointer",
  },
  {
    name: "an hour of the week",
    path: "/stats",
    text: "Longest streak",
    sources: ["components/charts/WeekClock.tsx"],
    // The last hour of Sunday, whose card stands at the right edge.
    open: hover('[id^="week-clock-"]', "last"),
    placed: "pointer",
  },
  {
    name: "a month of the year",
    path: "/stats",
    text: "Longest streak",
    sources: ["components/charts/PeriodBars.tsx"],
    open: hover('ol[aria-label^="Active and idle time for each month"] > li', "last"),
    placed: "pointer",
  },
  {
    name: "a session of the day",
    path: "/journal",
    text: "Journal",
    sources: ["features/journal/DaySection.tsx"],
    open: hover("[data-layout-hover]"),
    placed: "pointer",
  },
  // The browser of the checks has no camera, so the dialogs above say there
  // is none. These show the notice of one another app holds, with its button.
  {
    name: "scan a code with a held camera",
    path: "/cloud?camera=held",
    text: "Join from your computer",
    sources: ["features/cloud/JoinByCode.tsx"],
    open: heldCamera,
    only: "phone",
  },
  {
    name: "pair with a computer with a held camera",
    path: "/settings?camera=held",
    text: "Devices at home",
    sources: ["features/settings/PairWithDialog.tsx"],
    open: heldCamera,
    only: "phone",
  },
];

/** Files that draw a popup for others, and so open none of their own. */
export const POPUP_PARTS = ["components/ui/dialog.tsx", "components/ui/dropdown-menu.tsx", "components/charts/PlayCard.tsx"];

/** How a file draws a dialog, a menu or a chart's card, once for each. */
export const POPUP_MARKS =
  /<DialogContent\b|<DialogPrimitive\.Popup\b|<DropdownMenuContent\b|<MenuPrimitive\.Popup\b|<PlayCard\b|<ChartCard\b|\bdata-layout-popup\b/g;
