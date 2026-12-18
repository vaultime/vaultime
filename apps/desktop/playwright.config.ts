// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { defineConfig, type Project } from "@playwright/test";

// Each pass runs in the engine a platform ships, on the system where it draws
// text as players see it: Edge on Windows for WebView2, WebKit built for Linux
// for WebKitGTK, and Chromium for Android's WebView. Windows
// WebKit leaves out tabular figures and Linux Chromium rounds glyphs to whole
// pixels, so no pass runs anywhere else.
const DESKTOP_PORT = 4318;
const PHONE_PORT = 4319;
const desktop = { testMatch: [/probe\.spec\.ts$/, /desktop\.spec\.ts$/], baseURL: `http://localhost:${DESKTOP_PORT}` };
const android = { testMatch: [/probe\.spec\.ts$/, /android\.spec\.ts$/], baseURL: `http://localhost:${PHONE_PORT}` };
const windows: Project[] = [
  {
    name: "edge",
    testMatch: desktop.testMatch,
    use: {
      browserName: "chromium",
      channel: "msedge",
      viewport: { width: 1280, height: 800 },
      baseURL: desktop.baseURL,
      // Scrollbars take their room, as in the app.
      launchOptions: { ignoreDefaultArgs: ["--hide-scrollbars"] },
    },
  },
];
const linux: Project[] = [
  {
    name: "webkit",
    testMatch: desktop.testMatch,
    use: { browserName: "webkit", viewport: { width: 1280, height: 800 }, baseURL: desktop.baseURL },
  },
  // Each pass of android.spec.ts sets touch and the device scale.
  {
    name: "android",
    testMatch: android.testMatch,
    use: { browserName: "chromium", viewport: { width: 412, height: 915 }, baseURL: android.baseURL },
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
  // A click or a hover that cannot happen fails with its reason, well before the test's own time runs out.
  use: { locale: "en-US", timezoneId: "Europe/Berlin", reducedMotion: "reduce", actionTimeout: 10_000 },
  projects: process.platform === "win32" ? windows : process.platform === "linux" ? linux : [],
  webServer: {
    command: `node layout/serve.mjs ${DESKTOP_PORT} ${PHONE_PORT}`,
    url: desktop.baseURL,
    reuseExistingServer: !process.env.CI,
  },
});
