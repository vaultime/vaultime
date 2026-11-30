// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { test } from "@playwright/test";
import { SAMPLE_PAGES } from "../src/dev/sample-pages";
import { checkPage, PHONE_GATE, PHONE_SIZES, PHONE_STATES, startingAt, withState } from "./pages";

SAMPLE_PAGES.forEach(([path, text], index) => {
  for (const state of PHONE_STATES) {
    test(`${path} with ${state} on every phone`, async ({ page }, info) => {
      const sizes = startingAt(PHONE_SIZES, index);
      await checkPage(page, info, withState(path, state), text, sizes, { phone: true, gate: PHONE_GATE });
    });
  }
});
