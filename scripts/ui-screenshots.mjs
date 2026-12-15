// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Takes the screenshots of ui-screenshots.sh in the Microsoft Edge that ships
// with Windows, through Playwright. A page draws nothing until the library is
// read, and the sample library waits for the colors of every cover, which a
// browser decodes without a fixed time. So each capture waits for the page's
// heading, then for the network to go quiet, the fonts and every picture on
// the page, and fails when the page never draws.
//
//   node ui-screenshots.mjs <width> <height> <scale> <file> <url> [<file> <url> ...]

import { createRequire } from "node:module";
import path from "node:path";
import { fileURLToPath } from "node:url";

const repo = path.resolve(path.dirname(fileURLToPath(import.meta.url)), "..");
// Playwright comes with the app's packages.
const { chromium } = createRequire(path.join(repo, "apps/desktop/package.json"))("@playwright/test");
// How long a page may settle after it drew its data, in milliseconds.
const SETTLE_MS = 500;
// How long a page may take to draw its heading, in milliseconds.
const DRAW_TIMEOUT_MS = 60_000;

const [width, height, scale, ...shots] = process.argv.slice(2);
if (!scale || shots.length === 0 || shots.length % 2 !== 0) {
  console.error("usage: node ui-screenshots.mjs <width> <height> <scale> <file> <url> [<file> <url> ...]");
  process.exit(2);
}

const browser = await chromium.launch({ channel: "msedge" });
try {
  const context = await browser.newContext({
    viewport: { width: Number(width), height: Number(height) },
    deviceScaleFactor: Number(scale),
    reducedMotion: "reduce",
  });
  for (let at = 0; at < shots.length; at += 2) {
    const [file, url] = shots.slice(at, at + 2);
    const page = await context.newPage();
    await page.goto(url);
    // No page draws, its heading neither, before the library is read.
    await page.locator("h1").first().waitFor({ state: "attached", timeout: DRAW_TIMEOUT_MS });
    await page.waitForLoadState("networkidle");
    await page.evaluate(async () => {
      await document.fonts.ready;
      await Promise.all([...document.images].map((image) => image.decode().catch(() => undefined)));
    });
    await page.waitForTimeout(SETTLE_MS);
    await page.screenshot({ path: file });
    await page.close();
  }
} finally {
  await browser.close();
}
