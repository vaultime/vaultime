// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { Page } from "@playwright/test";
import { expect, test } from "./fixtures";
import { focusStop, probe, scrolled, settled, type Finding, type Rule, type ScrollOptions, type SettleOptions } from "./probe";

/** What the probe finds on a page made of `body`. */
async function probed(page: Page, body: string, phone = false, textScale = 1): Promise<Finding[]> {
  await page.setContent(
    `<!doctype html><html><head><style>body { margin: 0; font: 16px/1.4 sans-serif } p { margin: 0 }</style></head><body>${body}</body></html>`,
  );
  return (await page.evaluate(probe, { phone, textScale })).findings;
}

/** The rules the probe finds broken on a page made of `body`, leaving out allowed findings. */
async function broken(page: Page, body: string, phone = false, textScale = 1): Promise<Rule[]> {
  return (await probed(page, body, phone, textScale)).filter((finding) => !finding.allowed).map((finding) => finding.rule);
}

/** Rows of a label and a value pushed to the right, by the given style of the value. */
const valueRows = (values: string[], style: (index: number) => string, label = "flex: 1") =>
  `<div style="width: 300px">${values
    .map((value, index) => `<div style="display: flex"><span style="${label}">Label ${index}</span><span style="${style(index)}">${value}</span></div>`)
    .join("")}</div>`;

test.describe("the probe", () => {
  test("finds page wider than window", async ({ page }) => {
    expect(await broken(page, `<div style="width: 3000px">Wide</div>`)).toContain("page-overflow");
    expect(await broken(page, `<div>Fits</div>`)).toEqual([]);
  });

  test.describe("on a phone", () => {
    test.use({ isMobile: true, hasTouch: true, viewport: { width: 360, height: 780 } });

    test("finds a zoomed out page", async ({ page }) => {
      // A menu past the edge of the screen, which a phone zooms out to show
      // whole, and a bar fixed to the window, which grows with it.
      const bar = `<nav style="position: fixed; inset: auto 0 0; height: 48px"><span style="float: right">Library</span></nav>`;
      const menu = `<div style="position: absolute; top: 40px; left: 200px; width: 222px">A menu</div>`;
      await page.setContent(`<!doctype html><meta name="viewport" content="width=device-width, initial-scale=1"><body style="margin: 0">${bar}${menu}</body>`);
      const { findings } = await page.evaluate(probe, { phone: false, width: 360 });
      expect(findings.map(({ rule, detail, path }) => ({ rule, detail, path }))).toEqual([
        { rule: "page-overflow", detail: "62px wider than the 360px window, by the box that reaches furthest right", path: "html > body > div" },
      ]);
    });
  });

  test("finds content pushed past panel", async ({ page }) => {
    // A box that scrolls up and down scrolls sideways too, so the header
    // pushed past the panel makes the page's scroll area wider than it shows.
    const panel = `<div style="width: 600px; height: 400px; overflow: hidden"><main style="height: 400px; overflow-y: auto">
      <div style="display: flex; white-space: nowrap"><h1 style="margin: 0">A long page title</h1><aside style="flex-shrink: 0; width: 500px">Buttons</aside></div>
    </main></div>`;
    expect(await broken(page, panel)).toContain("sideways-scroll");
  });

  test("sideways strip needs an exception", async ({ page }) => {
    const strip = (allow: string) =>
      `<ul ${allow} style="width: 200px; overflow-x: auto; display: flex; gap: 8px; margin: 0; padding: 0">${'<li style="flex: none; width: 120px">Cover</li>'.repeat(5)}</ul>`;
    expect(await broken(page, strip(""))).toEqual(["sideways-scroll"]);
    expect(await broken(page, strip(`data-layout-allow="sideways-scroll -- a row of covers"`))).toEqual([]);
  });

  test("finds text past window edge", async ({ page }) => {
    // Text in a strip that scrolls sideways is fine.
    expect(await broken(page, `<p style="position: absolute; left: -60px">Half gone</p>`)).toEqual(["offscreen-text"]);
    const strip = `<div data-layout-allow="sideways-scroll -- covers" style="width: 200px; overflow-x: auto"><p style="width: 3000px">A long row of covers</p></div>`;
    expect(await broken(page, strip)).toEqual([]);
  });

  test("finds clipped text", async ({ page }) => {
    // Cut off without an ellipsis or a line clamp.
    const box = "width: 80px; overflow: hidden; white-space: nowrap";
    expect(await broken(page, `<div style="${box}">A label that does not fit</div>`)).toEqual(["clipped-text"]);
    expect(await broken(page, `<div style="${box}; text-overflow: ellipsis">A title that may shorten</div>`)).toEqual([]);
    const clamp = "width: 120px; display: -webkit-box; -webkit-line-clamp: 2; -webkit-box-orient: vertical; overflow: hidden";
    expect(await broken(page, `<div style="${clamp}">${"A story that runs on. ".repeat(8)}</div>`)).toEqual([]);
  });

  test("judges sides by their overflow", async ({ page }) => {
    // Lines below the fold of a box that scrolls up and down can be reached.
    const menu = (line: string) =>
      `<div style="width: 160px; height: 60px; overflow-x: hidden; overflow-y: auto">${line}${"<p>Another item</p>".repeat(6)}</div>`;
    expect(await broken(page, menu(""))).toEqual([]);
    expect(await broken(page, menu(`<p style="white-space: nowrap">An item far too long for the menu</p>`))).toEqual(["clipped-text"]);
    // A tight line is shorter than its text box, which cuts no ink.
    const tight = `<button style="overflow: hidden; white-space: nowrap; text-overflow: ellipsis; line-height: 1">Edit</button>`;
    expect(await broken(page, tight)).toEqual([]);
  });

  test("finds shortened control text", async ({ page }) => {
    const shortened = "width: 80px; overflow: hidden; white-space: nowrap; text-overflow: ellipsis";
    expect(await broken(page, `<button style="${shortened}">Read the journal now</button>`)).toEqual(["truncated-control"]);
    expect(await broken(page, `<a href="#" style="display: block; ${shortened}">A game with a long name</a>`)).toEqual([]);
    // Unless the link's text must show whole, like a tab's label.
    const tab = `<a href="#" style="display: block; width: 80px"><span data-layout-whole style="display: block; ${shortened}">Read the journal now</span></a>`;
    expect(await broken(page, tab)).toEqual(["truncated-control"]);
  });

  test("finds text over text", async ({ page }) => {
    const at = "position: absolute; top: 10px; left: 10px";
    expect(await broken(page, `<p style="${at}">Four hours</p><p style="${at}">01:24:11</p>`)).toContain("text-overlap");
    // A filled chip over the middle of a title leaves its ends showing.
    const chip = `<p style="${at}">A rather long session title here</p><span style="position: absolute; top: 8px; left: 110px; background: #333; color: #fff; padding: 2px 6px">Local</span>`;
    expect(await broken(page, chip)).toContain("text-overlap");
    // Text that lets the pointer through still counts where it is drawn.
    const card = `<div style="position: absolute; inset: 0; background: white"></div>`;
    const through = `${card}<p style="${at}; pointer-events: none">A label</p><p style="${at}">Another</p>`;
    expect(await broken(page, through)).toContain("text-overlap");
  });

  test("ignores lines under sticky bar", async ({ page }) => {
    // A line scrolls out from under a bar that sticks to its scroll area.
    const lines = Array.from({ length: 12 }, (_, i) => `<p style="margin: 0; line-height: 20px">Line ${i} of what the dialog says</p>`).join("");
    const footer = `<div style="position: sticky; bottom: 0; background: #222; padding: 4px"><button>Cancel</button></div>`;
    expect(await broken(page, `<div style="height: 120px; overflow-y: auto">${lines}${footer}</div>`)).toEqual([]);
    // Lines inside the bar itself still overlap.
    const at = "position: absolute; top: 4px; left: 4px";
    const crowded = `<div style="position: sticky; top: 0; height: 40px; background: #222"><p style="${at}">A title here</p><p style="${at}">2026</p></div>`;
    expect(await broken(page, `<div style="height: 120px; overflow-y: auto">${crowded}${lines}</div>`)).toContain("text-overlap");
  });

  test("measures shortened line as shown", async ({ page }) => {
    // Only what the box shows of a line it shortens counts.
    const shortened = `<p style="width: 200px; overflow: hidden; text-overflow: ellipsis; white-space: nowrap">${"A long hint ".repeat(40)}</p>`;
    expect(await broken(page, shortened)).toEqual([]);
  });

  test("finds stretched field or button", async ({ page }) => {
    await page.setViewportSize({ width: 1280, height: 800 });
    expect(await broken(page, `<input aria-label="Server" style="width: 900px">`)).toEqual(["stretched-control"]);
    expect(await broken(page, `<input aria-label="Server" style="width: 600px">`)).toEqual([]);
    // A row of a list may take the width, and a phone's window is narrower than the cap anyway.
    expect(await broken(page, `<button style="width: 900px">A chapter of the year</button>`)).toEqual([]);
    await page.setViewportSize({ width: 412, height: 915 });
    expect(await broken(page, `<input aria-label="Server" style="box-sizing: border-box; width: 100%">`)).toEqual([]);
  });

  test("finds hover-only controls on touch", async ({ page }) => {
    const menu = `<button aria-label="More" style="opacity: 0; width: 48px; height: 48px"><svg width="16" height="16"></svg></button>`;
    expect(await broken(page, menu, true)).toEqual(["hover-only"]);
    expect(await broken(page, menu)).toEqual([]);
    // A clear field over a swatch shows the swatch, and a control that lets touches through takes none.
    const swatch = `<label style="position: relative; display: block; width: 48px; height: 48px; background: teal"><input type="color" aria-label="Color" style="position: absolute; inset: 0; opacity: 0"></label>`;
    expect(await broken(page, swatch, true)).toEqual([]);
    expect(await broken(page, menu.replace("opacity: 0", "opacity: 0; pointer-events: none"), true)).toEqual([]);
    // A control that shows, but whose icon waits for the pointer.
    const icon = `<button aria-label="More" style="width: 48px; height: 48px; border: 1px solid gray"><svg width="16" height="16" style="opacity: 0"></svg></button>`;
    expect(await broken(page, icon, true)).toEqual(["hover-only"]);
    // Text kept for screen readers with a visible icon beside it is fine.
    const labelled = `<button style="width: 48px; height: 48px"><svg width="16" height="16"></svg><span style="opacity: 0">More</span></button>`;
    expect(await broken(page, labelled, true)).toEqual([]);
  });

  test("takes label as touch target", async ({ page }) => {
    // A label takes the touches of the input it holds.
    const radio = `<label style="display: flex; align-items: center; gap: 8px; min-height: 48px; width: 200px"><input type="radio" name="how">Shorten it</label>`;
    expect(await broken(page, radio, true)).toEqual([]);
    expect(await broken(page, `<input type="radio" name="how" aria-label="Shorten it">`, true)).toEqual(["small-target"]);
  });

  test("ignores covered or scrolled text", async ({ page }) => {
    // A title cut by the bottom of its panel never reaches the bar below it.
    const panel = `<div style="height: 20px; overflow: auto; font-size: 40px; line-height: 1">Four hours</div>`;
    const bar = `<p style="position: absolute; top: 24px; left: 0">01:24:11</p>`;
    expect(await broken(page, panel + bar)).toEqual([]);
    const cover = (fill: string) => `<div style="position: absolute; inset: 0; background: ${fill}"><p>A dialog</p></div>`;
    expect(await broken(page, `<p>Behind it</p>${cover("white")}`)).toEqual([]);
    expect(await broken(page, `<p>Behind it</p>${cover("oklch(0.2 0.01 300 / 0.9)")}`)).toEqual([]);
    // A fill that faint lets the text below show through.
    expect(await broken(page, `<p>Behind it</p>${cover("oklch(0.2 0.01 300 / 0.2)")}`)).toEqual(["text-overlap"]);
    // A panel's inner line drawn over its content covers nothing.
    const ring = `<style>.ring { position: relative; height: 200px } .ring::after { content: ""; position: absolute; inset: 0; pointer-events: none; box-shadow: inset 0 0 0 1px #888 }</style>`;
    const topBar = `<div style="position: absolute; inset: 0 0 auto; height: 40px; background: white"><p>A bar</p></div>`;
    expect(await broken(page, `${ring}<div class="ring"><p style="position: absolute; top: 10px">Behind it</p>${topBar}</div>`)).toEqual([]);
  });

  test("checks touch on phone only", async ({ page }) => {
    // Touch targets and the smallest text.
    const small = `<button style="width: 30px; height: 30px">+</button>`;
    expect(await broken(page, small, true)).toEqual(["small-target"]);
    expect(await broken(page, small)).toEqual([]);
    expect(await broken(page, `<button style="width: 48px; height: 48px">+</button>`, true)).toEqual([]);
    // A box laid over a smaller control takes the touch for it, unless the control clips it.
    const reach = `<style>.reach { position: relative; margin: 40px } .reach::after { content: ""; position: absolute; inset: -9px }</style>`;
    expect(await broken(page, `${reach}<button class="reach" style="width: 30px; height: 30px">+</button>`, true)).toEqual([]);
    expect(await broken(page, `${reach}<button class="reach" style="width: 30px; height: 30px; overflow: hidden">+</button>`, true)).toEqual([
      "small-target",
    ]);
    // And it covers no text beside it.
    expect(await broken(page, `${reach}<p style="display: flex"><button class="reach" style="width: 30px; height: 30px">+</button>Beside</p>`, true)).toEqual([]);
    // A box around it that hides what overflows cuts that box at its edge.
    const cut = `<div style="overflow: hidden; margin: 40px; width: 200px"><button class="reach" style="width: 30px; height: 30px; margin: 0">+</button></div>`;
    expect(await broken(page, `${reach}${cut}`, true)).toEqual(["small-target"]);
    // Rows that stand close lose the foot of each to the box of the next.
    const rows = `<div style="margin: 40px">${["One", "Two", "Three"].map((row) => `<button class="reach" style="display: block; width: 200px; height: 30px; margin: 0">${row}</button>`).join("")}</div>`;
    expect(await broken(page, `${reach}${rows}`, true)).toEqual(["small-target", "small-target"]);
    // An input hidden behind a swatch takes touches on its label.
    const swatch = `<label class="reach" style="display: inline-block; width: 30px; height: 30px; background: teal"><input type="color" aria-label="Your color" style="position: absolute; opacity: 0; width: 1px; height: 1px"></label>`;
    expect(await broken(page, `${reach}${swatch}`, true)).toEqual([]);
    expect(await broken(page, swatch, true)).toEqual(["small-target"]);
    expect(await broken(page, `<p style="font-size: 10px">Tiny</p>`, true)).toEqual(["tiny-text"]);
    expect(await broken(page, `<p style="font-size: 10px">Tiny</p>`)).toEqual([]);
  });

  test("floors allowed tiny text", async ({ page }) => {
    const tiny = (px: number) => `<p data-layout-allow="tiny-text -- letters of a day" style="font-size: ${px}px">M</p>`;
    expect(await broken(page, tiny(10), true)).toEqual([]);
    expect(await broken(page, tiny(8), true)).toEqual(["tiny-text"]);
  });

  test("sees only a focus that draws", async ({ page }) => {
    await page.setContent(`<!doctype html><style>
      button { outline: none; border: 0; background: none; margin: 8px }
      #ring:focus { outline: 2px solid red }
      #color:focus { outline-color: red }
      #shadow:focus { box-shadow: 0 0 0 0 red, 0 0 0 4px rgb(0 0 0 / 0) }
      #border:focus { border-color: red }
      #fill:focus { background: rgb(255 0 0 / 0.2) }
    </style>${["ring", "color", "shadow", "border", "fill"].map((id) => `<button id="${id}">${id}</button>`).join("")}`);
    const shows = async (id: string) => {
      await page.focus(`#${id}`);
      const stop = await page.evaluate(focusStop, "data-met");
      return stop !== null && stop !== "again" && stop.shows;
    };
    expect(await shows("ring")).toBe(true);
    expect(await shows("color")).toBe(false);
    expect(await shows("shadow")).toBe(false);
    expect(await shows("border")).toBe(false);
    expect(await shows("fill")).toBe(true);
    // The walk ends where it began.
    await page.focus("#ring");
    expect(await page.evaluate(focusStop, "data-met")).toBe("again");
  });

  test("finds badly wrapped play sentences", async ({ page }) => {
    // Sentences about play with too little or too much room a line.
    // Room for the widest box, also on a phone.
    await page.setViewportSize({ width: 2600, height: 800 });
    const words = "One long evening in a city that never sleeps, ".repeat(6);
    const prose = (width: string, text = words) => `<p style="font-family: 'Newsreader Variable', Georgia; width: ${width}">${text}</p>`;
    expect(await broken(page, prose("8ch"))).toEqual(["line-length"]);
    expect(await broken(page, prose("110ch"))).toEqual(["line-length"]);
    expect(await broken(page, prose("50ch"))).toEqual([]);
    // A short sentence that keeps to one line has no measure to judge, nor
    // does interface text in a narrow box.
    expect(await broken(page, prose("110ch", "A short evening."))).toEqual([]);
    expect(await broken(page, `<p style="width: 8ch">${words}</p>`)).toEqual([]);
    // A display sentence may wrap shorter, but not run on.
    const display = (width: string) => `<p style="font-family: 'Newsreader Variable'; font-size: 22px; width: ${width}">${words}</p>`;
    expect(await broken(page, display("12ch"))).toEqual([]);
    expect(await broken(page, display("110ch"))).toEqual(["line-length"]);
    // At twice the text the box holds half the characters it was made for.
    expect(await broken(page, prose("15ch"), false, 2)).toEqual([]);
  });

  test("judges tiny text before scaling", async ({ page }) => {
    // By the size the page gave it, before the phone's text size.
    expect(await broken(page, `<p style="font-size: 9.35px">Fine</p>`, true, 0.85)).toEqual([]);
    expect(await broken(page, `<p style="font-size: 20px">Tiny</p>`, true, 2)).toEqual(["tiny-text"]);
  });

  test("finds nearly aligned left edges", async ({ page }) => {
    const stack = (shift: number) => `<p>Library</p><p style="padding-left: ${shift}px">All games</p>`;
    expect(await broken(page, stack(2))).toEqual(["near-miss"]);
    expect(await broken(page, stack(0))).toEqual([]);
    expect(await broken(page, stack(12))).toEqual([]);
  });

  test("lines up right edges", async ({ page }) => {
    // Text pushed to the right lines up by its right edge.
    const values = ["7", "1984", "12"];
    expect(await broken(page, valueRows(values, () => ""))).toEqual([]);
    expect(await broken(page, valueRows(values, () => "margin-left: auto", ""))).toEqual([]);
    expect(await broken(page, valueRows(values, (index) => (index === 1 ? "padding-right: 2px" : "")))).toEqual(["near-miss"]);
    // A value with its unit in a span of its own ends where the unit ends.
    const split = ["<span>142</span><span>h</span>", "<span>7</span><span>h</span>"];
    expect(await broken(page, valueRows(split, () => ""))).toEqual([]);
    // A wrapper the value fills keeps the edge it is pushed to.
    const wrapped = `<div style="width: 300px">${["142h", "7h"]
      .map((value) => `<div style="display: flex"><span style="flex: 1">Label</span><div><div><span style="display: block">${value}</span></div></div></div>`)
      .join("")}</div>`;
    expect(await broken(page, wrapped)).toEqual([]);
  });

  test("edge checks skip centered text", async ({ page }) => {
    const column = `<div style="display: flex; flex-direction: column; align-items: center"><span>Short</span><span>A longer line</span></div>`;
    expect(await broken(page, column)).toEqual([]);
    const centered = `<p style="width: 120px; margin: 0 auto">A card</p><p style="width: 124px; margin: 0 auto">Another card</p>`;
    expect(await broken(page, centered)).toEqual([]);
  });

  test("finds off-center icon or item", async ({ page }) => {
    const icon = (shift: number) =>
      `<div style="display: flex; align-items: center; gap: 8px"><svg width="16" height="16" style="position: relative; top: ${shift}px"><rect width="16" height="16"/></svg><span>Journal</span></div>`;
    expect(await broken(page, icon(4))).toEqual(["off-center"]);
    expect(await broken(page, icon(0))).toEqual([]);
    // Cut by the bottom of its scroll area, the label's middle moves up.
    expect(await broken(page, `<div style="height: 30px; overflow: auto"><div style="height: 20px"></div>${icon(0)}</div>`)).toEqual([]);
    const row = (shift: number, font = "") =>
      `<div style="display: flex; gap: 8px"><span>14h 39m</span><span style="position: relative; top: ${shift}px; ${font}">this week</span></div>`;
    expect(await broken(page, row(3))).toEqual(["off-center"]);
    expect(await broken(page, row(0))).toEqual([]);
    // Two typefaces at one size sit on a baseline, not on their middles.
    expect(await broken(page, row(3, "font-family: serif"))).toEqual([]);
  });

  test("finds seal off its capitals", async ({ page }) => {
    // The ink of capitals and of the number in the page's fonts, as a seal measures them.
    await page.setContent("<!doctype html><body></body>");
    const { caps, figures } = await page.evaluate(() => {
      const context = document.createElement("canvas").getContext("2d")!;
      context.font = "400 16px sans-serif";
      const capital = context.measureText("H");
      context.font = "700 20px sans-serif";
      const number = context.measureText("25");
      return { caps: capital.actualBoundingBoxAscent, figures: number.actualBoundingBoxAscent - number.actualBoundingBoxDescent };
    });
    // A 28px seal of a 48 unit drawing, hung from the first line's baseline.
    const seal = (shift: number, numberShift = 0) =>
      `<p data-seal-line style="display: flex; align-items: flex-start; gap: 10px; width: 400px">
        <span style="width: 28px; flex-shrink: 0"><span style="position: relative; display: inline-block; width: 0; height: 0">
          <span style="position: absolute; left: 0; top: ${shift - caps / 2 - 14}px">
            <svg data-seal viewBox="0 0 48 48" width="28" height="28" style="display: block">
              <circle data-seal-ring cx="24" cy="24" r="21" fill="none" stroke="black" />
              <text data-seal-number x="24" y="${24 + figures / 2 + numberShift}" text-anchor="middle" font-size="20" font-weight="700" font-family="sans-serif">25</text>
            </svg>
          </span>
        </span></span>
        <span>You passed twenty-five hours in <em>Hades</em>, a line long enough to wrap onto a second one here.</span>
      </p>`;
    expect(await broken(page, seal(0))).toEqual([]);
    expect(await broken(page, seal(2))).toEqual(["off-center"]);
    expect(await broken(page, seal(0, 3))).toEqual(["off-center"]);
    // A seal of its own, as on a game's line of marks, has its number measured too.
    const alone = (numberShift: number) =>
      `<svg data-seal viewBox="0 0 48 48" width="52" height="52" style="display: block">
        <circle data-seal-ring cx="24" cy="24" r="21" fill="none" stroke="black" />
        <text data-seal-number x="24" y="${24 + figures / 2 + numberShift}" text-anchor="middle" font-size="20" font-weight="700" font-family="sans-serif">25</text>
      </svg>`;
    expect(await broken(page, alone(0))).toEqual([]);
    expect(await broken(page, alone(3))).toEqual(["off-center"]);
  });

  test("exceptions need a reason", async ({ page }) => {
    const strip = (allow: string) =>
      `<ul ${allow} style="width: 200px; overflow-x: auto; display: flex; margin: 0; padding: 0">${'<li style="flex: none; width: 120px">Cover</li>'.repeat(5)}</ul>`;
    const [allowed] = await probed(page, strip(`data-layout-allow="sideways-scroll -- a row -- of covers"`));
    expect(allowed).toMatchObject({ rule: "sideways-scroll", allowed: "a row -- of covers" });
    expect(await broken(page, strip(`data-layout-allow="sideways-scroll"`))).toEqual(["bad-allow", "sideways-scroll"]);
    expect(await broken(page, strip(`data-layout-allow="sideways-scrol -- a typo"`))).toEqual(["bad-allow", "sideways-scroll"]);
  });

  test("measures text of hidden boxes", async ({ page }) => {
    // Text that shows though its box is hidden or has no box.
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

test.describe("the settle", () => {
  // A box that takes another shape below 800 pixels once an observer of its
  // size heard of it, `later` as the year's calendar does a render later.
  const shaped = (later: string) => `<div id="shape">rows</div><script>
    const change = () => { shape.textContent = innerWidth < 800 ? "months" : "rows" };
    new ResizeObserver(() => ${later}).observe(document.documentElement);
  </script>`;
  // The same box, which takes its shape `frames` frames after the observer
  // heard of the size, each frame told by an observer of its own.
  const shapedLater = (frames: number) => `<div id="shape">rows</div><script>
    const ask = new MessageChannel();
    let left = 0;
    ask.port1.onmessage = () => new ResizeObserver((_, watch) => {
      watch.disconnect();
      if (--left > 0) ask.port2.postMessage(null);
      else shape.textContent = innerWidth < 800 ? "months" : "rows";
    }).observe(document.documentElement);
    new ResizeObserver(() => { left = ${frames}; ask.port2.postMessage(null) }).observe(document.documentElement);
  </script>`;
  const options = { width: 700, height: 600, quietMs: 50, quietFrames: 3, updateMaxMs: 3000, maxMs: 3000 };
  // Begins a settle in the page, which answers with the box's shape at that moment, as the check measures then.
  const begin = (page: Page, options: SettleOptions) =>
    page.evaluate(
      `void (window.answer = (${settled})(${JSON.stringify(options)}).then((answer) => ({ ...answer, shape: document.getElementById("shape")?.textContent })))`,
    );
  const answer = (page: Page) => page.evaluate("window.answer");

  test("awaits late size and shape", async ({ page }) => {
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.setContent(shaped("setTimeout(change)"));
    // The size reaches the page well after the settle began, as on a busy machine.
    await begin(page, options);
    await page.waitForTimeout(400);
    await page.setViewportSize({ width: options.width, height: options.height });
    expect(await answer(page)).toEqual({ sized: true, drawn: true, settled: true, shape: "months" });
  });

  test("waits frames for later shape", async ({ page }) => {
    // The shape comes two frames after the size.
    await page.setViewportSize({ width: 1000, height: 700 });
    await page.setContent(shaped("requestAnimationFrame(() => requestAnimationFrame(change))"));
    await begin(page, { ...options, quietMs: 0 });
    await page.setViewportSize({ width: options.width, height: options.height });
    expect(await answer(page)).toEqual({ sized: true, drawn: true, settled: true, shape: "months" });
  });

  test("counts the frames the browser draws", async ({ page }) => {
    // The checks fix the clock, which puts a timer in place of requestAnimationFrame.
    await page.clock.install();
    await page.setViewportSize({ width: 1000, height: 700 });
    const frames = 6;
    await page.setContent(shapedLater(frames));
    await begin(page, { ...options, quietFrames: frames + 2 });
    await page.setViewportSize({ width: options.width, height: options.height });
    // The clock's timers run ahead of the frames, as they did while WebKit held a frame back.
    await page.clock.runFor(4 * options.quietMs);
    expect(await answer(page)).toEqual({ sized: true, drawn: true, settled: true, shape: "months" });
  });

  test("limit leaves out frame waits", async ({ page }) => {
    await page.clock.install();
    await page.setViewportSize({ width: options.width, height: options.height });
    await page.setContent("<p>Still</p>");
    await begin(page, { ...options, maxMs: 300 });
    // Runs the clock far past the limit while the settle waits for frames alone.
    await page.clock.runFor(1000);
    expect(await answer(page)).toEqual({ sized: true, drawn: true, settled: true });
  });

  test("fails a page that keeps changing", async ({ page }) => {
    await page.setViewportSize({ width: options.width, height: options.height });
    await page.setContent(`<p id="shape">0</p><script>setInterval(() => shape.textContent++, 20)</script>`);
    expect(await page.evaluate(settled, { ...options, maxMs: 300 })).toEqual({ sized: true, drawn: true, settled: false });
  });

  test("tells size never taken", async ({ page }) => {
    await page.setContent("<p>Still</p>");
    expect(await page.evaluate(settled, { ...options, width: 123, maxMs: 300 })).toEqual({ sized: false, drawn: true, settled: false });
  });

  test("tells frame never drawn", async ({ page }) => {
    await page.setViewportSize({ width: options.width, height: options.height });
    // An observer of sizes that never reports, as a browser that holds its frames back for good.
    await page.setContent(`<p>Still</p><script>window.ResizeObserver = class { observe() {} disconnect() {} }</script>`);
    expect(await page.evaluate(settled, { ...options, updateMaxMs: 300 })).toEqual({ sized: true, drawn: false, settled: false });
  });
});

test.describe("the scroll settle", () => {
  // An area marked as the check marks the page's own, and what the page does as it scrolls.
  const area = (listener: string) => `<main data-layout-scroller="page" style="height: 200px; overflow-y: auto">
    <div id="tall" style="height: 2000px">top</div>
  </main><script>document.querySelector("main").addEventListener("scroll", ${listener})</script>`;
  // The settle waits for a frame once the page heard of its scroll, which a busy runner may give late.
  const options: ScrollOptions = { which: "page", step: 1, share: 0.9, quietRounds: 2, updateMaxMs: 3000, maxMs: 1000 };
  // What the scroll settle answers, the page's thread kept busy for `busyMs`
  // after the scroll, so the page hears of it that much later.
  const scrollAndWait = (page: Page, options: ScrollOptions, busyMs = 0) =>
    page.evaluate(`(() => {
      const answer = (${scrolled})(${JSON.stringify(options)});
      for (const end = performance.now() + ${busyMs}; performance.now() < end; );
      return answer;
    })()`);

  test("counts from when page heard", async ({ page }) => {
    await page.setContent(area(`() => (tall.textContent = "scrolled")`));
    expect(await scrollAndWait(page, options, 1.5 * options.maxMs)).toEqual({ heard: true, settled: true });
    await expect(page.locator("#tall")).toHaveText("scrolled");
  });

  test("fails a page that keeps changing", async ({ page }) => {
    // Changes in every task from the scroll on, as a page that renders again and again.
    await page.setContent(
      area(`() => {
        const queue = new MessageChannel();
        queue.port1.onmessage = () => ((tall.dataset.n = Math.random()), queue.port2.postMessage(null));
        queue.port2.postMessage(null);
      }`),
    );
    expect(await scrollAndWait(page, options)).toEqual({ heard: true, settled: false });
  });

  test("tells scroll never heard of", async ({ page }) => {
    // Runs before the check's own listener and keeps the scroll from it.
    await page.setContent(area(`(event) => event.stopImmediatePropagation()`));
    expect(await scrollAndWait(page, { ...options, updateMaxMs: 300 })).toEqual({ heard: false, settled: false });
  });
});
