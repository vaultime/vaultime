// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Draws the phone screenshots of the store texts in fastlane/ from the sample
// UI of the phone build with the made-up games, in a phone's window, and the
// feature graphic from assets/feature-graphic.html, which shows the first one.
//
//   cd apps/desktop && bash ../../scripts/layout-check.sh build
//   node ../../scripts/store-pictures.mjs
//
// Uses the Microsoft Edge that ships with Windows through Playwright.

import { spawn } from "node:child_process";
import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
const app = path.join(repo, "apps/desktop");
// Playwright comes with the app's packages.
const { chromium } = createRequire(path.join(app, "package.json"))("@playwright/test");
// The feature graphic loads its fonts and pictures from the repository, through this made-up origin.
const REPO_ORIGIN = "http://repo.localhost";
const images = path.join(repo, "fastlane/metadata/android/en-US/images");
const desktopPort = Number(process.env.PORT ?? 4438);
const phonePort = desktopPort + 1;
// A common phone: 360 by 800 CSS pixels at three device pixels each.
const PHONE = { width: 360, height: 800, scale: 3 };
// How long a page may settle after its text showed, in milliseconds.
const SETTLE_MS = 1500;
// A phone that lets Android never pause Vaultime and holds no play back or stand-in, so its pages show its play only.
const SAMPLE = "mock=fictional&android=1&ground=midnight&pausing=0&waiting=0&clockguess=0&standin=0";
// The evening the layout checks stand still at, which the sample play suits.
const SAMPLE_TIME = "2026-11-28T20:14:00+01:00";
const SHOTS = [
  ["1.png", "/home", "Active share"],
  ["2.png", "/journal", "Journal"],
  ["3.png", "/stats", "Longest streak"],
  ["4.png", "/library", "All games"],
  // The game with the longest history fills the chart of its last 30 days.
  ["5.png", "/library/game-1", "Sessions"],
];

const server = spawn(process.execPath, [path.join(app, "layout/serve.mjs"), String(desktopPort), String(phonePort)], {
  stdio: "inherit",
});
const browser = await chromium.launch({ channel: "msedge" });
try {
  await waitForServer(`http://localhost:${phonePort}/`);
  const phone = await browser.newContext({
    viewport: { width: PHONE.width, height: PHONE.height },
    deviceScaleFactor: PHONE.scale,
    isMobile: true,
    hasTouch: true,
    locale: "en-US",
    timezoneId: "Europe/Berlin",
    reducedMotion: "reduce",
  });
  for (const [file, route, text] of SHOTS) {
    const page = await phone.newPage();
    await page.clock.setFixedTime(new Date(SAMPLE_TIME));
    await page.goto(`http://localhost:${phonePort}${route}?${SAMPLE}`);
    await page.getByText(new RegExp(text)).first().waitFor();
    await page.waitForTimeout(SETTLE_MS);
    await page.screenshot({ path: path.join(images, "phoneScreenshots", file) });
    await page.close();
    console.log(path.join(images, "phoneScreenshots", file));
  }

  const banner = await browser.newPage({ viewport: { width: 1024, height: 500 }, deviceScaleFactor: 1 });
  await banner.route(`${REPO_ORIGIN}/**`, (route) =>
    route.fulfill({ path: path.join(repo, decodeURIComponent(new URL(route.request().url()).pathname)) }),
  );
  await banner.goto(`${REPO_ORIGIN}/assets/feature-graphic.html`);
  await banner.waitForLoadState("networkidle");
  await banner.evaluate(() => document.fonts.ready);
  await banner.screenshot({ path: path.join(images, "featureGraphic.png") });
  console.log(path.join(images, "featureGraphic.png"));
} finally {
  await browser.close();
  server.kill();
}

async function waitForServer(url) {
  for (let attempt = 0; attempt < 50; attempt++) {
    try {
      if ((await fetch(url)).ok) return;
    } catch {
      // Not listening yet.
    }
    await new Promise((resolve) => setTimeout(resolve, 200));
  }
  throw new Error(`no answer from ${url}`);
}
