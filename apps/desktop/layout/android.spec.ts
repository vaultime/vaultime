// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, test } from "@playwright/test";
import { SAMPLE_PAGES } from "../src/dev/sample-pages";
import { ANDROID_PASSES, checkPage, PHONE_STATES, TEXT_SCALES, withState, withTextScales } from "./pages";

for (const pass of ANDROID_PASSES) {
  test.describe(pass.name, () => {
    test.use({ isMobile: pass.touch, hasTouch: pass.touch, deviceScaleFactor: pass.deviceScale });
    SAMPLE_PAGES.forEach(([path, text], index) => {
      for (const state of PHONE_STATES) {
        test(`${path} with ${state}`, async ({ page }, info) => {
          const sizes = withTextScales(pass, index);
          await checkPage(page, info, withState(path, state), text, sizes, { phone: pass.touch, gate: pass.gate });
        });
      }
    });
  });
}

test("every page meets every text scale, and so does every size of a pass with enough of them", () => {
  const all = [...TEXT_SCALES].sort();
  for (const pass of ANDROID_PASSES) {
    const measured = SAMPLE_PAGES.map((_, index) => withTextScales(pass, index));
    for (const size of pass.sizes) {
      const scales = new Set(measured.flatMap((sizes) => sizes.filter((s) => s.name === size.name).map((s) => s.textScale)));
      expect([...scales].sort(), `${pass.name}, ${size.name}`).toEqual(all);
    }
    if (pass.sizes.length < TEXT_SCALES.length) continue;
    measured.forEach((sizes, index) => {
      expect([...new Set(sizes.map((s) => s.textScale))].sort(), `${pass.name}, page ${index}`).toEqual(all);
      expect(new Set(sizes.map((s) => s.name)).size, `${pass.name}, page ${index}`).toBe(pass.sizes.length);
    });
  }
});
