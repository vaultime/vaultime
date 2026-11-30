// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { test } from "@playwright/test";
import { SAMPLE_PAGES } from "../src/dev/sample-pages";
import { checkPage, PHONE_GATE, PHONE_SIZES, PHONE_STATES, withState } from "./pages";

for (const size of PHONE_SIZES) {
  test.describe(size.name, () => {
    test.use({ viewport: { width: size.width, height: size.height } });
    for (const [path] of SAMPLE_PAGES) {
      for (const state of PHONE_STATES) {
        test(`${path} with ${state}`, async ({ page }, info) => {
          await checkPage(page, info, withState(path, state), { phone: true, gate: PHONE_GATE });
        });
      }
    }
  });
}
