// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, test, type Page } from "@playwright/test";
import { probe, type Finding, type Rule } from "./probe";

/** What the probe finds on a page made of `body`. */
async function probed(page: Page, body: string, phone = false): Promise<Finding[]> {
  await page.setContent(
    `<!doctype html><html><head><style>body { margin: 0; font: 16px/1.4 sans-serif } p { margin: 0 }</style></head><body>${body}</body></html>`,
  );
  return (await page.evaluate(probe, { phone })).findings;
}

/** The rules the probe finds broken on a page made of `body`, leaving out allowed findings. */
async function broken(page: Page, body: string, phone = false): Promise<Rule[]> {
  return (await probed(page, body, phone)).filter((finding) => !finding.allowed).map((finding) => finding.rule);
}

test.describe("the probe", () => {
  test("finds a page wider than the window", async ({ page }) => {
    expect(await broken(page, `<div style="width: 3000px">Wide</div>`)).toContain("page-overflow");
    expect(await broken(page, `<div>Fits</div>`)).toEqual([]);
  });

  test("finds content pushed past a panel inside the page's scroll area", async ({ page }) => {
    // A box that scrolls up and down scrolls sideways too, so the header
    // pushed past the panel makes the page's scroll area wider than it shows.
    const panel = `<div style="width: 600px; height: 400px; overflow: hidden"><main style="height: 400px; overflow-y: auto">
      <div style="display: flex; white-space: nowrap"><h1 style="margin: 0">A long page title</h1><aside style="flex-shrink: 0; width: 500px">Buttons</aside></div>
    </main></div>`;
    expect(await broken(page, panel)).toContain("sideways-scroll");
  });

  test("takes a strip that scrolls sideways only with an exception", async ({ page }) => {
    const strip = (allow: string) =>
      `<ul ${allow} style="width: 200px; overflow-x: auto; display: flex; gap: 8px; margin: 0; padding: 0">${'<li style="flex: none; width: 120px">Cover</li>'.repeat(5)}</ul>`;
    expect(await broken(page, strip(""))).toEqual(["sideways-scroll"]);
    expect(await broken(page, strip(`data-layout-allow="sideways-scroll -- a row of covers"`))).toEqual([]);
  });

  test("finds text past the window's edge, but not in a strip that scrolls sideways", async ({ page }) => {
    expect(await broken(page, `<p style="position: absolute; left: -60px">Half gone</p>`)).toEqual(["offscreen-text"]);
    const strip = `<div data-layout-allow="sideways-scroll -- covers" style="width: 200px; overflow-x: auto"><p style="width: 3000px">A long row of covers</p></div>`;
    expect(await broken(page, strip)).toEqual([]);
  });

  test("checks touch targets and the smallest text on a phone only", async ({ page }) => {
    const small = `<button style="width: 30px; height: 30px">+</button>`;
    expect(await broken(page, small, true)).toEqual(["small-target"]);
    expect(await broken(page, small)).toEqual([]);
    expect(await broken(page, `<button style="width: 48px; height: 48px">+</button>`, true)).toEqual([]);
    expect(await broken(page, `<p style="font-size: 10px">Tiny</p>`, true)).toEqual(["tiny-text"]);
    expect(await broken(page, `<p style="font-size: 10px">Tiny</p>`)).toEqual([]);
  });

  test("takes exceptions with a reason and refuses them without", async ({ page }) => {
    const strip = (allow: string) =>
      `<ul ${allow} style="width: 200px; overflow-x: auto; display: flex; margin: 0; padding: 0">${'<li style="flex: none; width: 120px">Cover</li>'.repeat(5)}</ul>`;
    const [allowed] = await probed(page, strip(`data-layout-allow="sideways-scroll -- a row -- of covers"`));
    expect(allowed).toMatchObject({ rule: "sideways-scroll", allowed: "a row -- of covers" });
    expect(await broken(page, strip(`data-layout-allow="sideways-scroll"`))).toEqual(["bad-allow", "sideways-scroll"]);
    expect(await broken(page, strip(`data-layout-allow="sideways-scrol -- a typo"`))).toEqual(["bad-allow", "sideways-scroll"]);
  });

  test("measures text that shows though its box is hidden or has none", async ({ page }) => {
    const away = "position: absolute; left: -60px";
    expect(await broken(page, `<div style="visibility: hidden"><p style="visibility: visible; ${away}">Shown again</p></div>`)).toEqual(["offscreen-text"]);
    expect(await broken(page, `<p style="${away}"><span style="display: contents">Half gone</span></p>`)).toEqual(["offscreen-text"]);
  });

  test("leaves out what is not shown", async ({ page }) => {
    const hidden = [
      `<div style="display: none; width: 3000px">Gone</div>`,
      `<p style="opacity: 0; position: absolute; left: -60px">Faded</p>`,
      `<p style="visibility: hidden; position: absolute; left: -60px">Hidden</p>`,
      `<p style="position: absolute; width: 1px; height: 1px; overflow: hidden; clip-path: inset(50%)">For screen readers</p>`,
      `<details><summary>Event log</summary><p style="position: absolute; top: 40px; width: 3000px">Thu 04:49 PM</p></details><p style="position: absolute; top: 40px">Totals</p>`,
    ];
    for (const body of hidden) expect(await broken(page, body)).toEqual([]);
  });
});
