// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { defineConfig, type Project } from "@playwright/test";

// Each pass runs in the engine a platform ships, on the system where it draws
// text as players see it: Edge on Windows for WebView2, WebKit built for Linux
// for WebKitGTK, and Chromium in phone mode for Android's WebView. Windows
// WebKit leaves out tabular figures and Linux Chromium rounds glyphs to whole
// pixels, so no pass runs anywhere else.
const desktop = [/probe\.spec\.ts$/, /desktop\.spec\.ts$/];
const phone = [/probe\.spec\.ts$/, /phone\.spec\.ts$/];
const windows: Project[] = [
  { name: "edge", testMatch: desktop, use: { browserName: "chromium", channel: "msedge", viewport: { width: 1280, height: 800 } } },
];
const linux: Project[] = [
  { name: "webkit", testMatch: desktop, use: { browserName: "webkit", viewport: { width: 1280, height: 800 } } },
  {
    name: "phone",
    testMatch: phone,
    use: { browserName: "chromium", viewport: { width: 412, height: 915 }, deviceScaleFactor: 2.625, isMobile: true, hasTouch: true },
  },
];
// Runs here and in the Linux image share the folder, so each keeps its own results.
const run = process.env.LAYOUT_RUN ?? process.platform;

export default defineConfig({
  testDir: "layout",
  outputDir: `layout-results/${run}`,
  fullyParallel: true,
  forbidOnly: !!process.env.CI,
  workers: process.env.CI ? 4 : undefined,
  reporter: [["list"], ["html", { outputFolder: `layout-report/${run}`, open: "never" }]],
  use: { locale: "en-US", timezoneId: "Europe/Berlin", reducedMotion: "reduce" },
  projects: process.platform === "win32" ? windows : process.platform === "linux" ? linux : [],
});
