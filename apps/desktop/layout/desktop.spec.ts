// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import fs from "node:fs";
import { expect, test } from "@playwright/test";
import { SAMPLE_PAGES } from "../src/dev/sample-pages";
import { checkPage, DESKTOP_SIZES, DESKTOP_STATES, withState } from "./pages";

for (const size of DESKTOP_SIZES) {
  test.describe(`${size.name} window`, () => {
    test.use({ viewport: { width: size.width, height: size.height } });
    for (const [path] of SAMPLE_PAGES) {
      for (const state of DESKTOP_STATES) {
        test(`${path} with ${state}`, async ({ page }, info) => {
          await checkPage(page, info, withState(path, state), { phone: false, gate: true });
        });
      }
    }
  });
}

test("CI runs the Linux passes in the image of this Playwright", () => {
  const ci = fs.readFileSync(new URL("../../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const lock = JSON.parse(fs.readFileSync(new URL("../package-lock.json", import.meta.url), "utf8"));
  const version = lock.packages["node_modules/@playwright/test"].version;
  expect(ci).toContain(`image: mcr.microsoft.com/playwright:v${version}-noble`);
});

test("the sizes are the window presets and the smallest free window of the core", () => {
  const constants = fs.readFileSync(new URL("../src-tauri/src/constants.rs", import.meta.url), "utf8");
  const presets = [...constants.matchAll(/\("(\w+)", (\d+), (\d+)\)/g)].map(([, , width, height]) => `${width}x${height}`);
  const minimum = ["WIDTH", "HEIGHT"].map((side) => constants.match(new RegExp(`WINDOW_MIN_${side}_PX: f64 = (\\d+)`))?.[1]);
  expect(DESKTOP_SIZES.map((size) => `${size.width}x${size.height}`)).toEqual([minimum.join("x"), ...presets]);
});
