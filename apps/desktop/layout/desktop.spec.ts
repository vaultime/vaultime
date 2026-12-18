// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import fs from "node:fs";
import type { Page } from "@playwright/test";
import { expect, test } from "./fixtures";
import { FIRST_PLAY_PAGES, MEASURED_PAGES } from "../src/dev/sample-pages";
import {
  checkFocus,
  checkPage,
  checkPopup,
  DESKTOP_SIZES,
  DESKTOP_STATES,
  DESKTOP_TEXT_SCALES,
  DESKTOP_WORST_TEXT,
  markedJournal,
  popupSizes,
  startingAt,
  withDesktopTextScales,
  withState,
} from "./pages";
import { POPUP_MARKS, POPUP_PARTS, SAMPLE_POPUPS } from "./popups";

MEASURED_PAGES.forEach(([path, text], index) => {
  for (const state of DESKTOP_STATES) {
    test(`${path} with ${state}`, async ({ page }, info) => {
      // At every window size.
      const sizes = startingAt(DESKTOP_SIZES, index);
      await checkPage(page, info, withState(path, state), text, sizes, { phone: false, gate: true });
    });
  }
});

// The larger text sizes of Settings, each page opened once.
MEASURED_PAGES.forEach(([path, text], index) => {
  test(`${path} with larger text`, async ({ page }, info) => {
    await checkPage(page, info, withState(path, DESKTOP_STATES[0]), text, withDesktopTextScales(index), { phone: false, gate: true });
  });
});

test("every larger text size measured", () => {
  // Each page and each window size meet every larger text size.
  const all = [...DESKTOP_TEXT_SCALES].sort();
  const measured = MEASURED_PAGES.map((_, index) => withDesktopTextScales(index));
  for (const sizes of measured) expect([...new Set(sizes.map((size) => size.textScale))].sort()).toEqual(all);
  for (const { name } of DESKTOP_SIZES) {
    const scales = new Set(measured.flatMap((sizes) => sizes.filter((size) => size.name === name).map((size) => size.textScale)));
    expect([...scales].sort(), name).toEqual(all);
  }
});

// Every stop of the keyboard shows the focus, at the standard window.
const standard = DESKTOP_SIZES.find((size) => size.name === "standard")!;
MEASURED_PAGES.forEach(([path, text]) => {
  test(`${path} shows where the keyboard is`, async ({ page }) => {
    await checkFocus(page, withState(path, DESKTOP_STATES[0]), text, standard);
  });
});

// A fresh install's pages before the first session, every size and the keyboard.
FIRST_PLAY_PAGES.forEach(([path, text], index) => {
  test(`${path} of a fresh install`, async ({ page }, info) => {
    await checkPage(page, info, withState(path, "mock=empty"), text, startingAt(DESKTOP_SIZES, index), { phone: false, gate: true });
    await checkFocus(page, withState(path, "mock=empty"), text, standard);
  });
});

// A day of the journal with a mark under a line, its seal on the line's
// capitals, at every window size and the largest text.
test("journal with a mark", async ({ page }, info) => {
  const path = await markedJournal(page, DESKTOP_STATES[0]);
  const sizes = [...DESKTOP_SIZES, DESKTOP_WORST_TEXT];
  await checkPage(page, info, withState(path, DESKTOP_STATES[0]), "You passed", sizes, { phone: false, gate: true });
});

// Home's header with the game in front finished a day ago, its seal on
// the capitals of the line beside it, at every window size and the largest text.
test("home with a mark", async ({ page }, info) => {
  const sizes = [...DESKTOP_SIZES, DESKTOP_WORST_TEXT];
  await checkPage(page, info, withState("/home?live=2", DESKTOP_STATES[0]), "Finished", sizes, { phone: false, gate: true });
});

// The steps and the search stay under the pointer from week to week, month to
// month and page to page, whatever the sentences say and how long the page is.
const boxOf = async (page: Page, name: string) => {
  const box = await page.getByRole("button", { name }).boundingBox();
  return box && [box.x, box.y].map(Math.round).join();
};
for (const [path, back] of [
  ["/journal", "Previous week"],
  // A month still to come opens this month.
  ["/stats?month=2100-01", "Previous month"],
] as const) {
  test(`${path} keeps its steps in place`, async ({ page }) => {
    for (const size of [DESKTOP_SIZES[0], DESKTOP_SIZES[2], DESKTOP_WORST_TEXT]) {
      await page.setViewportSize(size);
      await page.goto(withState(path, DESKTOP_STATES[0]));
      const places = new Set<string | null>();
      const titles = new Set<string | null>();
      for (let step = 0; step < 8; step += 1) {
        const heading = page.getByRole("heading", { level: 1 });
        await expect(page.getByRole("button", { name: back })).toBeVisible();
        const title = await heading.textContent();
        titles.add(title);
        places.add(await boxOf(page, back));
        if (await page.getByRole("button", { name: back }).getAttribute("aria-disabled")) break;
        await page.getByRole("button", { name: back }).click();
        await expect(heading).not.toHaveText(title ?? "");
      }
      expect(titles.size, "steps taken").toBeGreaterThan(2);
      expect([...places], size.name).toHaveLength(1);
    }
  });
}

test("search stays in place", async ({ page }) => {
  await page.setViewportSize(DESKTOP_SIZES[2]);
  const places = new Set<string | null>();
  for (const path of ["/home", "/journal", "/stats", "/library", "/library?launcher=epic", "/settings"]) {
    await page.goto(withState(path, DESKTOP_STATES[0]));
    await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
    places.add(await boxOf(page, "Search games, notes and pages"));
  }
  expect([...places]).toHaveLength(1);
});

// The bar while only the timer for play away runs, which a running session
// takes the place of in the sample library, in the smallest window at each text size.
test("timer for play away", async ({ page }, info) => {
  const sizes = [DESKTOP_SIZES[0], ...DESKTOP_TEXT_SCALES.map((textScale) => ({ ...DESKTOP_SIZES[0], textScale }))];
  await checkPage(page, info, withState("/library", "mock=unplayed&away=1"), "All games", sizes, { phone: false, gate: true });
});

// The key row of Settings, This PC, while the ledger's key waits for the
// credential store, in the smallest window at each text size.
test("ledger key that waits", async ({ page }, info) => {
  const sizes = [DESKTOP_SIZES[0], ...DESKTOP_TEXT_SCALES.map((textScale) => ({ ...DESKTOP_SIZES[0], textScale }))];
  await checkPage(page, info, withState("/settings", `${DESKTOP_STATES[0]}&key=waiting`), "Appearance", sizes, { phone: false, gate: true });
});

// The row of Settings, This PC, for a data folder copied from another PC,
// in the smallest window at each text size.
test("copied data folder", async ({ page }, info) => {
  const sizes = [DESKTOP_SIZES[0], ...DESKTOP_TEXT_SCALES.map((textScale) => ({ ...DESKTOP_SIZES[0], textScale }))];
  await checkPage(page, info, withState("/settings", `${DESKTOP_STATES[0]}&copied`), "Appearance", sizes, { phone: false, gate: true });
});

// The smallest free window and the compact preset squeeze a dialog most, and
// the smallest at the largest text even more.
const SQUEEZING = ["free minimum", "compact"];
const desktopPopups = SAMPLE_POPUPS.filter((popup) => popup.only !== "phone");

desktopPopups.forEach((popup, index) => {
  test(`${popup.name} popup`, async ({ page }, info) => {
    const sizes = [...popupSizes(DESKTOP_SIZES, SQUEEZING, index), DESKTOP_WORST_TEXT];
    await checkPopup(page, info, popup, withState(popup.path, DESKTOP_STATES[0]), sizes, { phone: false, gate: true });
  });
});

test("every window size meets popups", () => {
  const met = new Set(desktopPopups.flatMap((_, index) => popupSizes(DESKTOP_SIZES, SQUEEZING, index).map((size) => size.name)));
  expect([...met].sort()).toEqual(DESKTOP_SIZES.map((size) => size.name).sort());
});

test("list opens every drawn popup", () => {
  // Every dialog, menu and chart card of the pages.
  const src = new URL("../src/", import.meta.url);
  const files = (fs.readdirSync(src, { recursive: true }) as string[])
    .map((file) => file.replaceAll("\\", "/"))
    .filter((file) => file.endsWith(".tsx") && !file.endsWith(".test.tsx") && !file.startsWith("dev/"))
    .filter((file) => !POPUP_PARTS.includes(file));
  // Each file is opened at least as often as it draws a popup.
  const short = files.flatMap((file) => {
    const drawn = fs.readFileSync(new URL(file, src), "utf8").match(POPUP_MARKS)?.length ?? 0;
    const opened = SAMPLE_POPUPS.filter((popup) => popup.sources.includes(file)).length;
    return opened < drawn ? [`${file} draws ${drawn} and opens ${opened}`] : [];
  });
  expect(short).toEqual([]);
  const named = [...SAMPLE_POPUPS.flatMap((popup) => popup.sources), ...POPUP_PARTS];
  expect(named.filter((file) => !fs.existsSync(new URL(file, src)))).toEqual([]);
});

test("CI image matches Playwright", () => {
  // CI runs the Linux passes in the image of this version of Playwright.
  const ci = fs.readFileSync(new URL("../../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const lock = JSON.parse(fs.readFileSync(new URL("../package-lock.json", import.meta.url), "utf8"));
  const version = lock.packages["node_modules/@playwright/test"].version;
  expect(ci).toContain(`image: mcr.microsoft.com/playwright:v${version}-noble`);
});

test("sizes follow core windows", () => {
  // The window presets and the smallest free window of the core.
  const constants = fs.readFileSync(new URL("../src-tauri/src/constants.rs", import.meta.url), "utf8");
  const presets = [...constants.matchAll(/\("(\w+)", (\d+), (\d+)\)/g)].map(([, , width, height]) => `${width}x${height}`);
  const minimum = ["WIDTH", "HEIGHT"].map((side) => constants.match(new RegExp(`WINDOW_MIN_${side}_PX: f64 = (\\d+)`))?.[1]);
  expect(DESKTOP_SIZES.map((size) => `${size.width}x${size.height}`)).toEqual([minimum.join("x"), ...presets]);
});
