// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, type Page, type TestInfo } from "@playwright/test";
import { TEXT_SIZE_CHOICES_PERCENT } from "../src/lib/constants";
import { CARD_ROOT, POPUP_ROOT, type SamplePopup } from "./popups";
import { probe, type Finding } from "./probe";

export interface Size {
  name: string;
  width: number;
  height: number;
  /**
   * The text size of an Android phone, as `--os-text-scale` tells the page.
   * A desktop pass tells it the size picked in Settings the same way, as
   * both grow the text alike.
   */
  textScale?: number;
  /**
   * The keyboard's height in CSS pixels. The window is the size without it,
   * which the Android app tells the page, and the page sits above it.
   */
  keyboard?: number;
}

/** The window presets of the core and the smallest free window, as `constants.rs` has them. */
export const DESKTOP_SIZES: Size[] = [
  { name: "free minimum", width: 900, height: 600 },
  { name: "compact", width: 1024, height: 640 },
  { name: "standard", width: 1280, height: 800 },
  { name: "large", width: 1536, height: 960 },
  { name: "extra large", width: 1920, height: 1200 },
];

/**
 * The two largest text sizes a desktop offers, which squeeze a page most.
 * The smaller ones lie between them and the default.
 */
export const DESKTOP_TEXT_SCALES = TEXT_SIZE_CHOICES_PERCENT.slice(-2).map((percent) => percent / 100);

/** The smallest window at the largest text, which squeezes a page and a popup most. */
export const DESKTOP_WORST_TEXT: Size = { ...DESKTOP_SIZES[0], textScale: Math.max(...DESKTOP_TEXT_SCALES) };

/**
 * The window sizes for the nth page, each at one of those text sizes in
 * turn, so every page and every size meets both, and the worst case always.
 */
export function withDesktopTextScales(n: number): Size[] {
  const scaled = startingAt(DESKTOP_SIZES, n).map((size, i) => ({
    ...size,
    textScale: DESKTOP_TEXT_SCALES[(n + i) % DESKTOP_TEXT_SCALES.length],
  }));
  const worst = scaled.some((size) => size.name === DESKTOP_WORST_TEXT.name && size.textScale === DESKTOP_WORST_TEXT.textScale);
  return worst ? scaled : [...scaled, DESKTOP_WORST_TEXT];
}

/** The sample data each page opens with. */
export const DESKTOP_STATES = ["mock=fictional"];
export const PHONE_STATES = ["mock=fictional&android=1"];

/**
 * Whether findings on phones fail, and on tablets, foldables and Chromebook
 * windows. Both do, as the desktop's do. A new pass may only report until
 * its pages are ready.
 */
export const PHONE_GATE = true;
export const TABLET_GATE = true;

/**
 * Text sizes of Android, from the smallest to twice the default. Each page
 * meets each of them at some size and each size at some page, rather than
 * every size at every scale.
 */
export const TEXT_SCALES = [0.85, 1, 1.3, 1.5, 2];

/** One pass over the Android app: its windows in dp and how they are used. */
export interface AndroidPass {
  name: string;
  sizes: Size[];
  /** Touch, or a mouse and keyboard as in a Chromebook window. */
  touch: boolean;
  /** Device pixels to a dp. */
  deviceScale: number;
  gate: boolean;
  /** Measures the first size once more at the largest text, its worst case. */
  worstCase: boolean;
}

/**
 * Phones from the smallest window Android allows to the smallest display
 * size and in landscape, tablets and foldables around the width classes of
 * Material at 600 and 840 dp and in both orientations, and Chromebook
 * windows wide and narrow.
 */
export const ANDROID_PASSES: AndroidPass[] = [
  {
    name: "phones",
    touch: true,
    deviceScale: 2.625,
    gate: PHONE_GATE,
    worstCase: true,
    sizes: [
      { name: "smallest phone", width: 320, height: 711 },
      { name: "small phone", width: 360, height: 780 },
      { name: "phone", width: 412, height: 915 },
      { name: "phone at a small display size", width: 484, height: 1076 },
      { name: "small phone in landscape", width: 780, height: 360 },
      { name: "phone in landscape", width: 915, height: 412 },
      { name: "phone with the keyboard up", width: 412, height: 555, keyboard: 360 },
    ],
  },
  {
    name: "tablets and foldables",
    touch: true,
    deviceScale: 2,
    gate: TABLET_GATE,
    worstCase: false,
    sizes: [
      { name: "just under medium", width: 599, height: 900 },
      { name: "medium", width: 600, height: 900 },
      { name: "square inner display", width: 802, height: 802 },
      { name: "just under expanded", width: 839, height: 900 },
      { name: "expanded", width: 840, height: 900 },
      { name: "4:3 tablet upright", width: 768, height: 1024 },
      { name: "4:3 tablet across", width: 1024, height: 768 },
      { name: "tablet upright", width: 800, height: 1280 },
      { name: "tablet across", width: 1280, height: 800 },
      { name: "tablet across with the keyboard up", width: 1280, height: 450, keyboard: 350 },
    ],
  },
  {
    name: "Chromebook windows",
    touch: false,
    deviceScale: 1.25,
    gate: TABLET_GATE,
    worstCase: false,
    sizes: [
      { name: "Chromebook window", width: 1600, height: 900 },
      { name: "narrow window", width: 480, height: 640 },
    ],
  },
];

/**
 * The sizes of a pass for the nth page, each at a text scale that turns with
 * the page and the size, so every page meets every scale and every size
 * meets every scale across the pages.
 */
export function withTextScales(pass: AndroidPass, n: number): Size[] {
  const scaled = startingAt(pass.sizes, n).map((size) => ({
    ...size,
    textScale: TEXT_SCALES[(n + pass.sizes.indexOf(size)) % TEXT_SCALES.length],
  }));
  const largest = Math.max(...TEXT_SCALES);
  return pass.worstCase ? [...scaled, { ...pass.sizes[0], textScale: largest }] : scaled;
}

/** The evening every sample page is opened on, so times and relative dates stay put. */
const SAMPLE_TIME = "2026-11-28T20:14:00+01:00";
// A page that loaded or changed size has settled once its document stayed
// unchanged this long, as observers of its size may wait on timers.
const QUIET_MS = 150;
// It waits at most this long for that.
const SETTLE_MAX_MS = 3000;
// A scrolled page has settled once this many rounds of its task queue went
// by without a change, so the renders the scroll started have run.
const SCROLL_QUIET_ROUNDS = 2;
// A page that keeps loading after it settled is settled again, at most this often.
const LOAD_ROUNDS = 5;
// The page's own scroll area is probed at this many screens at most, and a
// page that needs more fails, so none is measured only in part. The longest,
// Stats on a phone held across at the largest text, needs 17.
const MAX_SCROLL_STEPS = 20;
// Each step scrolls by this share of a screen, so lines at the fold count.
const SCROLL_SHARE = 0.9;
const STILL = "*, *::before, *::after { transition: none !important; animation: none !important; caret-color: transparent !important }";
const BOX_COLOR = "#ff3b5c";

/**
 * Waits two frames, so a scroll has been told, then until the document stops
 * changing. A page that still changes after SETTLE_MAX_MS fails, as it would
 * be measured halfway.
 */
async function settle(page: Page) {
  const quiet = await page.evaluate(
    ({ quiet, max }) =>
      new Promise<boolean>((resolve) => {
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            let timer = setTimeout(() => done(true), quiet);
            const limit = setTimeout(() => done(false), max);
            const observer = new MutationObserver(() => {
              clearTimeout(timer);
              timer = setTimeout(() => done(true), quiet);
            });
            observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
            function done(settled: boolean) {
              observer.disconnect();
              clearTimeout(timer);
              clearTimeout(limit);
              resolve(settled);
            }
          }),
        );
      }),
    { quiet: QUIET_MS, max: SETTLE_MAX_MS },
  );
  expect.soft(quiet, `the page settled within ${SETTLE_MAX_MS} ms at ${page.url()}`).toBe(true);
}

/**
 * Scrolls the marked areas, the page's own to a step or the others to their
 * end, and waits until the page took it in: each area told of its scroll,
 * then a few rounds of the page's task queue without a change. React
 * queues the renders a scroll starts on that same queue, so they have run
 * by then, and nothing waits for a quiet spell that a scroll seldom needs.
 * A page still changing after SETTLE_MAX_MS fails.
 */
async function scrollAndSettle(page: Page, which: "page" | "other", step = 0) {
  const calmed = await page.evaluate(
    ({ which, step, share, rounds, max }) =>
      new Promise<boolean>((resolve) => {
        let changed = false;
        let calm = 0;
        let unheard = 0;
        const observer = new MutationObserver(() => (changed = true));
        observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
        const limit = setTimeout(() => done(false), max);
        const queue = new MessageChannel();
        queue.port1.onmessage = () => {
          calm = changed ? 0 : calm + 1;
          changed = false;
          if (calm >= rounds) done(true);
          else queue.port2.postMessage(null);
        };
        const drain = () => requestAnimationFrame(() => queue.port2.postMessage(null));
        for (const area of document.querySelectorAll(`[data-layout-scroller=${which}]`)) {
          const before = area.scrollTop;
          area.scrollTop = which === "page" ? step * area.clientHeight * share : area.scrollHeight;
          if (area.scrollTop === before) continue;
          unheard++;
          // Runs after the page's own listeners, so the renders they start are queued.
          area.addEventListener("scroll", () => --unheard || drain(), { once: true });
        }
        if (!unheard) drain();
        function done(calmed: boolean) {
          observer.disconnect();
          clearTimeout(limit);
          queue.port1.close();
          resolve(calmed);
        }
      }),
    { which, step, share: SCROLL_SHARE, rounds: SCROLL_QUIET_ROUNDS, max: SETTLE_MAX_MS },
  );
  expect.soft(calmed, `the page settled within ${SETTLE_MAX_MS} ms after a scroll at ${page.url()}`).toBe(true);
}

/**
 * Opens a sample page still: a fixed clock, no motion, its text there, and
 * fonts, pictures and data in. Returns what it logged as errors.
 */
async function openStill(page: Page, path: string, text: string, benign?: RegExp) {
  const errors: string[] = [];
  // Loads still on their way. Waiting for none beats waiting for the network
  // to stay silent, which costs half a second on every page.
  let loading = 0;
  page.on("request", () => loading++);
  page.on("requestfinished", () => loading--);
  page.on("requestfailed", () => loading--);
  page.on("pageerror", (error) => {
    if (!benign?.test(String(error))) errors.push(String(error));
  });
  page.on("console", (message) => {
    // A failed load is named with its address below.
    if (message.type() === "error" && !message.text().startsWith("Failed to load resource")) errors.push(message.text());
  });
  page.on("response", (response) => {
    if (response.status() >= 400) errors.push(`${response.status()} ${new URL(response.url()).pathname}`);
  });
  // A load given up because the page moved on is no error.
  page.on("requestfailed", (request) => {
    const reason = request.failure()?.errorText ?? "";
    if (!/abort|cancel/i.test(reason)) errors.push(`${reason} ${new URL(request.url()).pathname}`);
  });
  // Dates stand still while timers run, so a page that waits on one settles.
  await page.clock.setFixedTime(new Date(SAMPLE_TIME));
  await page.goto(path);
  // Some sizes hide the text, so it only has to be there.
  await page.getByText(new RegExp(text)).first().waitFor({ state: "attached" });
  await page.addStyleTag({ content: STILL });
  for (let round = 0; round < LOAD_ROUNDS; round++) {
    await expect.poll(() => loading, { message: "loads of the page" }).toBe(0);
    await page.evaluate(() =>
      Promise.all([document.fonts.ready, ...[...document.images].map((image) => image.decode().catch(() => undefined))]),
    );
    await settle(page);
    if (loading === 0) break;
  }
  expect.soft(loading, `loads still running after ${LOAD_ROUNDS} rounds at ${path}`).toBe(0);
  return errors;
}

/**
 * Marks the page's scroll areas, the largest as the one stepped through and
 * the others to be seen at their end. Says how many steps the largest needs.
 */
async function markScrollers(page: Page) {
  return page.evaluate((share) => {
    const areas = [...document.querySelectorAll("*")].filter(
      (el) => /(auto|scroll)/.test(getComputedStyle(el).overflowY) && el.scrollHeight > el.clientHeight + 1,
    );
    areas.sort((a, b) => b.clientWidth * b.clientHeight - a.clientWidth * a.clientHeight);
    const [largest, ...others] = areas;
    if (!largest) return 1;
    largest.setAttribute("data-layout-scroller", "page");
    for (const other of others) other.setAttribute("data-layout-scroller", "other");
    return Math.ceil(largest.scrollHeight / (largest.clientHeight * share));
  }, SCROLL_SHARE);
}

/** Draws boxes around findings, takes the shot and takes the boxes away. */
async function shotWithBoxes(page: Page, findings: Finding[]) {
  await page.evaluate(
    ({ boxes, color }) => {
      for (const box of boxes) {
        const mark = document.createElement("div");
        mark.setAttribute("data-layout-mark", "");
        mark.style.cssText = `position: fixed; z-index: 2147483647; pointer-events: none; left: ${box.x - 2}px; top: ${box.y - 2}px; width: ${box.w + 4}px; height: ${box.h + 4}px; outline: 2px solid ${color}; border-radius: 3px`;
        document.body.appendChild(mark);
      }
    },
    { boxes: findings.flatMap((finding) => (finding.box ? [finding.box] : [])), color: BOX_COLOR },
  );
  const shot = await page.screenshot();
  await page.evaluate(() => document.querySelectorAll("[data-layout-mark]").forEach((mark) => mark.remove()));
  return shot;
}

const describe = (finding: Finding) => `${finding.rule}: ${finding.detail} (${finding.path})`;

/**
 * Opens a sample page once and probes it at each size in turn, screen by
 * screen through its scroll area, and judges what it finds: findings
 * without an exception fail where `gate` says so and are only reported
 * otherwise. Errors the page logs always fail.
 */
export async function checkPage(
  page: Page,
  info: TestInfo,
  path: string,
  text: string,
  sizes: Size[],
  options: { phone: boolean; gate: boolean },
) {
  // Each size keeps the time a test of its own would have.
  info.setTimeout(info.timeout * sizes.length);
  const [first] = sizes;
  await page.setViewportSize({ width: first.width, height: first.height });
  const errors = await openStill(page, path, text);
  for (const size of sizes) {
    if (size !== first) {
      // Back at the top, as a page opens, before the size changes and settles.
      await page.evaluate(() => {
        for (const marked of document.querySelectorAll("[data-layout-scroller]")) {
          marked.scrollTop = 0;
          marked.removeAttribute("data-layout-scroller");
        }
      });
      await page.setViewportSize({ width: size.width, height: size.height });
    }
    await tellEnvironment(page, size);
    if (size !== first || size.textScale || size.keyboard) await settle(page);
    await checkSize(page, info, size, options);
  }
  expect.soft(errors, "errors the page logged").toEqual([]);
}

/**
 * Tells the page the text size and the keyboard of a size as the Android
 * app would, or that there are none.
 */
async function tellEnvironment(page: Page, size: Size) {
  const values: Record<string, string | null> = {
    "--os-text-scale": size.textScale ? String(size.textScale) : null,
    "--keyboard": size.keyboard ? `${size.keyboard}px` : null,
    "--window-width": size.keyboard ? `${size.width}px` : null,
    "--window-height": size.keyboard ? `${size.height + size.keyboard}px` : null,
  };
  await page.evaluate((values) => {
    const root = document.documentElement.style;
    for (const [name, value] of Object.entries(values)) {
      if (value) root.setProperty(name, value);
      else root.removeProperty(name);
    }
    window.dispatchEvent(new Event("page-environment"));
  }, values);
}

/** How many stops of the keyboard a page is walked through at most: its bars and the start of its content. */
const FOCUS_STOPS = 40;
/** Every page has at least this many: the places of its rail or tabs and its search. */
const FOCUS_MIN_STOPS = 5;
/** Marks the elements the walk met, so it ends where the focus comes round again. */
const MET = "data-layout-met";

/**
 * Walks the page with Tab, as a player with a keyboard does, and fails for
 * a stop that shows nothing of the focus: the control, what it holds and the
 * boxes just around it look the same once it loses the focus. The focus then
 * goes back, so Tab goes on from there in every engine.
 */
export async function checkFocus(page: Page, path: string, text: string, size: Size) {
  await page.setViewportSize({ width: size.width, height: size.height });
  const errors = await openStill(page, path, text);
  const unseen: string[] = [];
  let met = 0;
  for (let stop = 0; stop < FOCUS_STOPS; stop++) {
    await page.keyboard.press("Tab");
    const seen = await page.evaluate((mark) => {
      const el = document.activeElement;
      if (!(el instanceof HTMLElement) || el === document.body) return null;
      if (el.hasAttribute(mark)) return "again";
      const PROPS = ["outline-style", "outline-width", "outline-color", "box-shadow", "background-color", "border-color", "color", "text-decoration-line", "opacity"];
      const near = [el, ...[...el.querySelectorAll("*")].slice(0, 40)];
      for (let node = el.parentElement, up = 0; node && up < 3; node = node.parentElement, up++) near.push(node);
      const looks = () =>
        near
          .flatMap((node) => [getComputedStyle(node), getComputedStyle(node, "::after"), getComputedStyle(node, "::before")])
          .map((style) => PROPS.map((prop) => style.getPropertyValue(prop)).join("|"))
          .join("\n");
      const focused = looks();
      el.blur();
      const shows = focused !== looks();
      el.setAttribute(mark, "");
      el.focus({ preventScroll: true });
      const name = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 40);
      const path = [el, el.parentElement, el.parentElement?.parentElement]
        .filter(Boolean)
        .map((node) => node!.tagName.toLowerCase())
        .join(" < ");
      return { name: `${name || el.tagName.toLowerCase()} (${path})`, shows };
    }, MET);
    if (!seen) continue;
    if (seen === "again") break;
    met++;
    if (!seen.shows) unseen.push(seen.name);
  }
  expect.soft(met, "stops of the keyboard").toBeGreaterThanOrEqual(FOCUS_MIN_STOPS);
  expect.soft(unseen, `keyboard stops that show no focus at ${size.name}`).toEqual([]);
  expect.soft(errors, "errors the page logged").toEqual([]);
}

/** Probes the open page at the size it has. */
async function checkSize(page: Page, info: TestInfo, size: Size, options: { phone: boolean; gate: boolean }) {
  const label = size.textScale ? `${size.name}, text at ${Math.round(size.textScale * 100)}%` : size.name;
  const needed = await markScrollers(page);
  const steps = Math.min(needed, MAX_SCROLL_STEPS);
  expect.soft(needed, `screens of the page at ${label}, each measured`).toBeLessThanOrEqual(MAX_SCROLL_STEPS);
  const found = new Map<string, Finding>();
  let shot = false;
  const measure = async (screen: string) => {
    const { findings } = await page.evaluate(probe, { phone: options.phone, textScale: size.textScale ?? 1 });
    const fresh = findings.filter((finding) => !found.has(describe(finding)));
    for (const finding of fresh) found.set(describe(finding), finding);
    const failing = fresh.filter((finding) => !finding.allowed);
    // A pass that only reports keeps the first screen of each size, enough to see what it finds.
    const shoot = options.gate || !shot;
    if (failing.length && shoot) {
      shot = true;
      await info.attach(`${label}, ${screen}`, { body: await shotWithBoxes(page, failing), contentType: "image/png" });
    }
  };
  for (let step = 0; step < steps; step++) {
    if (step > 0) await scrollAndSettle(page, "page", step);
    await measure(`screen ${step + 1}`);
  }
  // The other scroll areas, like the rail's list, once at their end.
  const others = await page.locator("[data-layout-scroller=other]").count();
  if (others) {
    await scrollAndSettle(page, "other");
    await measure("other scroll areas at their end");
  }
  const all = [...found.values()];
  await info.attach(`${label}, findings`, { body: JSON.stringify(all, null, 2), contentType: "application/json" });
  const failing = all.filter((finding) => !finding.allowed).map(describe);
  if (options.gate) expect.soft(failing, `layout findings at ${label}, each with an exception or a fix`).toEqual([]);
  else if (failing.length) info.annotations.push({ type: "reported", description: `${label}: ${failing.length} findings:\n${failing.join("\n")}` });
}

/**
 * Opens a popup from its page and probes it alone at each size, the rest of
 * the page left to the checks of the pages.
 */
export async function checkPopup(
  page: Page,
  info: TestInfo,
  popup: SamplePopup,
  path: string,
  sizes: Size[],
  options: { phone: boolean; gate: boolean },
) {
  info.setTimeout(info.timeout * sizes.length);
  const [first] = sizes;
  const root = popup.placed === "pointer" ? CARD_ROOT : POPUP_ROOT;
  await page.setViewportSize({ width: first.width, height: first.height });
  // WebKit reports a size observer whose change moves a menu again in the
  // same frame this way, though nothing went wrong.
  const errors = await openStill(page, path, popup.text, /ResizeObserver loop/);
  const measure = async (size: Size) => {
    const { findings, texts } = await page.evaluate(probe, { phone: options.phone, textScale: size.textScale ?? 1, root });
    return { texts, failing: findings.filter((finding) => !finding.allowed) };
  };
  for (const size of sizes) {
    if (size !== first) await page.setViewportSize({ width: size.width, height: size.height });
    await tellEnvironment(page, size);
    // A page may lay out anew for this size, like the year's calendar, so
    // what opens the popup is found once that is done.
    if (size !== first || size.textScale) await settle(page);
    // A dialog opens once and keeps to the middle of the window. A menu
    // closes and a card leaves with the pointer, and each opens again where
    // this size puts what opened it.
    if (size !== first && popup.placed) {
      if (popup.placed === "trigger") await page.keyboard.press("Escape");
      else await page.mouse.move(0, 0);
      await page.locator(root).first().waitFor({ state: "hidden" });
    }
    if (size === first || popup.placed) await popup.open(page);
    // Some open by themselves once their page has loaded.
    await page.locator(root).first().waitFor();
    await page.evaluate(scrollPopup, { selector: root, end: false });
    await settle(page);
    const label = size.textScale ? `${size.name}, text at ${Math.round(size.textScale * 100)}%` : size.name;
    const top = await measure(size);
    expect.soft(top.texts, `${popup.name} open at ${label}`).toBeGreaterThan(0);
    const views = [{ label, failing: top.failing }];
    // A popup taller than the window is measured again at its end.
    if (await page.evaluate(scrollPopup, { selector: root, end: true })) {
      await settle(page);
      views.push({ label: `${label}, at its end`, failing: (await measure(size)).failing });
    }
    for (const view of views) {
      if (view.failing.length && (options.gate || size === first)) {
        await info.attach(view.label, { body: await shotWithBoxes(page, view.failing), contentType: "image/png" });
      }
      const described = view.failing.map(describe);
      if (options.gate) expect.soft(described, `layout findings of ${popup.name} at ${view.label}`).toEqual([]);
      else if (described.length) {
        info.annotations.push({ type: "reported", description: `${view.label}: ${described.length} findings:\n${described.join("\n")}` });
      }
    }
  }
  expect.soft(errors, "errors the page logged").toEqual([]);
}

/** Scrolls each box of the popup that scrolls to its start or its end, and says whether one does. */
function scrollPopup({ selector, end }: { selector: string; end: boolean }) {
  const scope = document.querySelector(selector);
  if (!scope) return false;
  let scrolls = false;
  for (const box of [scope, ...scope.querySelectorAll("*")]) {
    const { overflowY } = getComputedStyle(box);
    if ((overflowY === "auto" || overflowY === "scroll") && box.scrollHeight > box.clientHeight + 1) {
      box.scrollTop = end ? box.scrollHeight : 0;
      scrolls = true;
    }
  }
  return scrolls;
}

/**
 * The sizes the nth popup is measured at: the ones named, which squeeze a
 * popup most, and one of the others in turn, so every size meets popups. On
 * a phone each takes a text scale in turn as well.
 */
export function popupSizes(sizes: Size[], squeezing: string[], n: number, scaled = false): Size[] {
  const squeezed = squeezing.map((name) => sizes.find((size) => size.name === name)!);
  const others = sizes.filter((size) => !squeezing.includes(size.name));
  const picked = [...squeezed, others[n % others.length]];
  return scaled ? picked.map((size, i) => ({ ...size, textScale: TEXT_SCALES[(n + i) % TEXT_SCALES.length] })) : picked;
}

/** The sizes starting at the nth, so each size is the first a page opens at for some page. */
export const startingAt = (sizes: Size[], n: number) => sizes.map((_, i) => sizes[(i + n) % sizes.length]);

/** A sample path with its state. */
export const withState = (path: string, state: string) => `${path}${path.includes("?") ? "&" : "?"}${state}`;
