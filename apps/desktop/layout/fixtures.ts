// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { test as base } from "@playwright/test";

export { expect } from "@playwright/test";

/** How long a browser may take to open its first page, in milliseconds. */
const FIRST_PAGE_TIMEOUT_MS = 90_000;

// The first page of a browser starts its renderer and GPU processes, which
// on a cold Windows runner took four Edge windows starting at once more than
// the 30 s of a whole test. Each worker opens that page in a time of its own
// before its first test, so a slow start no longer fails that test, and a
// browser that hangs still fails here, named.
// eslint-disable-next-line @typescript-eslint/no-empty-object-type -- Playwright takes {} for no fixtures of a test
export const test = base.extend<{}, { firstPage: void }>({
  firstPage: [
    async ({ browser }, use) => {
      const context = await browser.newContext();
      await context.newPage();
      await context.close();
      await use();
    },
    { scope: "worker", auto: true, timeout: FIRST_PAGE_TIMEOUT_MS, title: "the first page of the browser" },
  ],
});
