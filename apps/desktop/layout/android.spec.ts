// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, test } from "./fixtures";
import { FIRST_PLAY_PAGES, MEASURED_PAGES } from "../src/dev/sample-pages";
import {
  ANDROID_PASSES,
  checkFocus,
  checkPage,
  checkPopup,
  markedJournal,
  PHONE_STATES,
  popupSizes,
  TEXT_SCALES,
  withState,
  withTextScales,
} from "./pages";
import { SAMPLE_POPUPS } from "./popups";

for (const pass of ANDROID_PASSES) {
  test.describe(pass.name, () => {
    test.use({ isMobile: pass.touch, hasTouch: pass.touch, deviceScaleFactor: pass.deviceScale });
    MEASURED_PAGES.forEach(([path, text], index) => {
      for (const state of PHONE_STATES) {
        test(`${path} with ${state}`, async ({ page }, info) => {
          const sizes = withTextScales(pass, index);
          await checkPage(page, info, withState(path, state), text, sizes, { phone: pass.touch, gate: pass.gate });
        });
      }
    });
  });
}

// A day of the journal with a mark under a line, its seal on the line's capitals, in every pass.
for (const pass of ANDROID_PASSES) {
  test.describe(pass.name, () => {
    test.use({ isMobile: pass.touch, hasTouch: pass.touch, deviceScaleFactor: pass.deviceScale });
    test("journal with a mark", async ({ page }, info) => {
      const path = await markedJournal(page, PHONE_STATES[0]);
      const sizes = withTextScales(pass, 0);
      await checkPage(page, info, withState(path, PHONE_STATES[0]), "You passed", sizes, { phone: pass.touch, gate: pass.gate });
    });
    // Home's header with the game in front finished a day ago.
    test("home with a mark", async ({ page }, info) => {
      const sizes = withTextScales(pass, 0);
      const path = withState("/home?live=2", PHONE_STATES[0]);
      await checkPage(page, info, path, "Finished", sizes, { phone: pass.touch, gate: pass.gate });
    });
  });
}

// A keyboard on a Chromebook also walks the compact shell, in a narrow window.
const chromebook = ANDROID_PASSES.find((pass) => pass.name === "Chromebook windows")!;
const narrow = chromebook.sizes.find((size) => size.name === "narrow window")!;
test.describe("keyboard in a narrow window", () => {
  test.use({ deviceScaleFactor: chromebook.deviceScale });
  MEASURED_PAGES.forEach(([path, text]) => {
    test(`${path} shows where the keyboard is`, async ({ page }) => {
      await checkFocus(page, withState(path, PHONE_STATES[0]), text, narrow);
    });
  });
});

// The pages before the first session, on phones and tablets. A phone without
// games of its own opens on picking them, so these have their games picked.
for (const pass of ANDROID_PASSES.filter((each) => each.touch)) {
  test.describe(`nothing played yet on ${pass.name}`, () => {
    test.use({ isMobile: true, hasTouch: true, deviceScaleFactor: pass.deviceScale });
    FIRST_PLAY_PAGES.forEach(([path, text], index) => {
      test(path, async ({ page }, info) => {
        const sizes = withTextScales(pass, index);
        await checkPage(page, info, withState(path, "mock=unplayed&android=1"), text, sizes, { phone: true, gate: pass.gate });
      });
    });
  });
}

// The screens a phone shows before the library, in every pass: the start
// notices of a database that did not open, and the setup's steps for usage
// access and for picking games, which a phone without games of its own opens on.
const FIRST_SCREENS: [state: string, text: string][] = [
  [`${PHONE_STATES[0]}&start=asks`, "Restore the backup"],
  [`${PHONE_STATES[0]}&start=stopped`, "Vaultime cannot start"],
  [`${PHONE_STATES[0]}&start=restored`, "Started from a backup"],
  [`${PHONE_STATES[0]}&access=off`, "Give usage access"],
  ["mock=empty&android=1", "Pick your games"],
];
for (const pass of ANDROID_PASSES) {
  test.describe(`first screens on ${pass.name}`, () => {
    test.use({ isMobile: pass.touch, hasTouch: pass.touch, deviceScaleFactor: pass.deviceScale });
    FIRST_SCREENS.forEach(([state, text], index) => {
      test(state, async ({ page }, info) => {
        const sizes = withTextScales(pass, index);
        await checkPage(page, info, withState("/home", state), text, sizes, { phone: pass.touch, gate: pass.gate });
      });
    });
  });
}

// The popups at the sizes and text scales of a phone, the narrowest and the
// lowest window always. A tablet and a Chromebook window show them as a
// desktop window does.
const phones = ANDROID_PASSES.find((pass) => pass.name === "phones")!;
const SQUEEZING = ["smallest phone", "small phone in landscape"];
const phonePopups = SAMPLE_POPUPS.filter((popup) => popup.only !== "desktop");

// The timer for play away, the one live bar a phone shows, over the tabs or
// at the foot of the rail.
test.describe("timer for play away", () => {
  test.use({ isMobile: true, hasTouch: true, deviceScaleFactor: phones.deviceScale });
  test("on phones", async ({ page }, info) => {
    const sizes = withTextScales(phones, 0);
    await checkPage(page, info, withState("/home", `${PHONE_STATES[0]}&away=1`), "Active share", sizes, { phone: true, gate: phones.gate });
  });
});

// Settings with a picture as the background, which no sample page picks, so
// its buttons, which wrap on a phone, are measured too: on the narrowest
// phone and a common one, and on the narrowest at the largest text.
const PICTURE_PHONES = ["smallest phone", "phone"];
test.describe("a background picture", () => {
  test.use({ isMobile: true, hasTouch: true, deviceScaleFactor: phones.deviceScale });
  test("on phones", async ({ page }, info) => {
    const picked = phones.sizes.filter((size) => PICTURE_PHONES.includes(size.name));
    const sizes = [...picked, { ...picked[0], textScale: Math.max(...TEXT_SCALES) }];
    await checkPage(page, info, withState("/settings", `${PHONE_STATES[0]}&bg=1`), "Use a game's art", sizes, { phone: true, gate: phones.gate });
  });
});

test.describe("popups on phones", () => {
  test.use({ isMobile: true, hasTouch: true, deviceScaleFactor: phones.deviceScale });
  phonePopups.forEach((popup, index) => {
    test(`${popup.name} popup`, async ({ page }, info) => {
      const sizes = popupSizes(phones.sizes, SQUEEZING, index, true);
      await checkPopup(page, info, popup, withState(popup.path, PHONE_STATES[0]), sizes, { phone: true, gate: phones.gate });
    });
  });
});

// The popups on tablets and foldables, by touch at their text scales, where
// the shell turns medium and in the window the keyboard makes lowest always.
const tablets = ANDROID_PASSES.find((pass) => pass.name === "tablets and foldables")!;
const TABLET_SQUEEZING = ["medium", "tablet across with the keyboard up"];
test.describe("popups on tablets", () => {
  test.use({ isMobile: true, hasTouch: true, deviceScaleFactor: tablets.deviceScale });
  phonePopups.forEach((popup, index) => {
    test(`${popup.name} popup`, async ({ page }, info) => {
      const sizes = popupSizes(tablets.sizes, TABLET_SQUEEZING, index, true);
      await checkPopup(page, info, popup, withState(popup.path, PHONE_STATES[0]), sizes, { phone: true, gate: tablets.gate });
    });
  });
});

test("tablet popups meet every size", () => {
  // Every window size of the pass and every text scale.
  const measured = phonePopups.flatMap((_, index) => popupSizes(tablets.sizes, TABLET_SQUEEZING, index, true));
  expect([...new Set(measured.map((size) => size.name))].sort()).toEqual(tablets.sizes.map((size) => size.name).sort());
  expect([...new Set(measured.map((size) => size.textScale))].sort()).toEqual([...TEXT_SCALES].sort());
});

test("phone popups meet every size", () => {
  // Every window size of the pass and every text scale.
  const measured = phonePopups.flatMap((_, index) => popupSizes(phones.sizes, SQUEEZING, index, true));
  expect([...new Set(measured.map((size) => size.name))].sort()).toEqual(phones.sizes.map((size) => size.name).sort());
  expect([...new Set(measured.map((size) => size.textScale))].sort()).toEqual([...TEXT_SCALES].sort());
});

test("every text scale is measured", () => {
  // At every size of a pass, and on every page of a pass with sizes enough.
  const all = [...TEXT_SCALES].sort();
  for (const pass of ANDROID_PASSES) {
    const measured = MEASURED_PAGES.map((_, index) => withTextScales(pass, index));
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
