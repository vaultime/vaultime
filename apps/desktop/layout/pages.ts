// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, type Page, type TestInfo } from "@playwright/test";
import { TEXT_SIZE_CHOICES_PERCENT } from "../src/lib/constants";
import type { SessionList } from "../src/lib/types";
import { CARD_ROOT, POPUP_ROOT, type SamplePopup } from "./popups";
import { focusStop, probe, scrolled, settled, type Finding } from "./probe";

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

/** What a page asks the sample core for, through the mock of Tauri's calls. */
interface SampleCore {
  __TAURI_INTERNALS__?: { invoke: (command: string) => Promise<SessionList> };
}

/**
 * The journal on the day of the newest hour mark of the sample library in
 * `state`, as its core works them out at the sample evening, so a page of
 * the journal with a mark under a line follows the sample history. It asks
 * in a page of its own, as the loads of another address would run on into
 * those the check counts on `page`.
 */
export async function markedJournal(page: Page, state: string): Promise<string> {
  const scout = await page.context().newPage();
  await scout.clock.setFixedTime(new Date(SAMPLE_TIME));
  await scout.goto(withState("/journal", state));
  // Waited for on its own, as waitForFunction takes the promise of an async
  // function for its answer, also one that gives null.
  await scout.waitForFunction(() => (window as SampleCore).__TAURI_INTERNALS__ !== undefined);
  const day = await scout.evaluate(async () => {
    const list = await (window as SampleCore).__TAURI_INTERNALS__!.invoke("list_sessions");
    return Object.values(list.milestones)
      .flatMap((game) => game.reached)
      .flatMap((mark) => (mark.what.kind === "hours" && mark.day ? [mark.day] : []))
      .sort()
      .at(-1);
  });
  if (!day) throw new Error("the sample library has no hour mark");
  await scout.close();
  return `/journal?day=${day}`;
}

// A page that loaded or changed size has settled once its document stayed
// unchanged this long, also after the last frame below, as observers of its
// size may wait on timers.
const QUIET_MS = 150;
// And for this many frames the browser draws, counted once the window has
// its new size, as a shape an observer of a size picks comes a frame and a
// render after it.
const QUIET_FRAMES = 3;
// The document may keep changing at most this long, and the window take
// this long to have its size.
const SETTLE_MAX_MS = 3000;
// A scrolled page has settled once this many rounds of its task queue went
// by without a change, so the renders the scroll started have run.
const SCROLL_QUIET_ROUNDS = 2;
// WebKit tells a page of a scroll and runs its observers of sizes only in
// its next rendering update, which came over 3 s late on a busy runner and
// 6.1 s late with four browsers on one CPU, while the page sat idle. A page
// cannot change with what it has not been told, so a settle waits this long
// for each such update, and SETTLE_MAX_MS leaves that wait out.
const UPDATE_MAX_MS = 15_000;
// A page that keeps loading after it settled is settled again, at most this often.
const LOAD_ROUNDS = 5;
// The page's own scroll area is probed at this many screens at most, and a
// page that needs more fails, so none is measured only in part. The longest,
// Settings on the smallest phone at the largest text, needs 21.
const MAX_SCROLL_STEPS = 24;
// Each step scrolls by this share of a screen, so lines at the fold count.
const SCROLL_SHARE = 0.9;
const STILL = "*, *::before, *::after { transition: none !important; animation: none !important; caret-color: transparent !important }";
const BOX_COLOR = "#ff3b5c";

/**
 * Waits until the window has the size the check set and the document then
 * stopped changing, see `settled`. A page that keeps changing for
 * SETTLE_MAX_MS fails, as it would be measured halfway, and so does a frame
 * the browser does not draw within UPDATE_MAX_MS.
 */
async function settle(page: Page) {
  const size = page.viewportSize();
  if (!size) throw new Error("the checks set the window's size before they settle a page");
  const { sized, drawn, settled: quiet } = await page.evaluate(settled, {
    ...size,
    quietMs: QUIET_MS,
    quietFrames: QUIET_FRAMES,
    updateMaxMs: UPDATE_MAX_MS,
    maxMs: SETTLE_MAX_MS,
  });
  expect.soft(sized, `the window took ${size.width}x${size.height} within ${SETTLE_MAX_MS} ms at ${page.url()}`).toBe(true);
  expect.soft(drawn, `the browser drew each frame of the settle within ${UPDATE_MAX_MS} ms at ${page.url()}`).toBe(true);
  expect.soft(quiet || !sized || !drawn, `the page settled after less than ${SETTLE_MAX_MS} ms of changes at ${page.url()}`).toBe(true);
}

/**
 * Scrolls the marked areas, the page's own to a step or the others to their
 * end, and waits until the page took it in, see `scrolled`. A page still
 * changing SETTLE_MAX_MS after it heard of its scroll fails, and so does a
 * scroll it does not hear of within UPDATE_MAX_MS.
 */
async function scrollAndSettle(page: Page, which: "page" | "other", step = 0) {
  const { heard, settled: quiet } = await page.evaluate(scrolled, {
    which,
    step,
    share: SCROLL_SHARE,
    quietRounds: SCROLL_QUIET_ROUNDS,
    updateMaxMs: UPDATE_MAX_MS,
    maxMs: SETTLE_MAX_MS,
  });
  expect.soft(heard, `the page heard of a scroll within ${UPDATE_MAX_MS} ms at ${page.url()}`).toBe(true);
  expect.soft(quiet || !heard, `the page settled within ${SETTLE_MAX_MS} ms after a scroll at ${page.url()}`).toBe(true);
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

/** How many stops of the keyboard a page is walked through at most. A page with more fails, so none is walked only in part. */
const FOCUS_STOPS = 400;
/** Every page has at least this many: the places of its rail or tabs and its search. */
const FOCUS_MIN_STOPS = 5;
/** Marks the elements the walk met, so it ends where the focus comes round again. */
const MET = "data-layout-met";

/**
 * Walks the whole page with Tab, as a player with a keyboard does, until the
 * focus comes round again, and fails for a stop that shows nothing of the
 * focus (see `focusStop`).
 */
export async function checkFocus(page: Page, path: string, text: string, size: Size) {
  await page.setViewportSize({ width: size.width, height: size.height });
  const errors = await openStill(page, path, text);
  const unseen: string[] = [];
  let met = 0;
  let round = false;
  for (let stop = 0; stop < FOCUS_STOPS && !round; stop++) {
    await page.keyboard.press("Tab");
    const seen = await page.evaluate(focusStop, MET);
    if (!seen) continue;
    if (seen === "again") round = true;
    else {
      met++;
      if (!seen.shows) unseen.push(seen.name);
    }
  }
  expect.soft(round, `the focus came round within ${FOCUS_STOPS} stops`).toBe(true);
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
    const { findings } = await page.evaluate(probe, { phone: options.phone, textScale: size.textScale ?? 1, width: size.width });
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
    const { findings, texts } = await page.evaluate(probe, { phone: options.phone, textScale: size.textScale ?? 1, root, width: size.width });
    return { texts, failing: findings.filter((finding) => !finding.allowed) };
  };
  // Judged as it shows, so its picture shows the same.
  const judge = async (size: Size, label: string, failing: Finding[]) => {
    if (failing.length && (options.gate || size === first)) {
      await info.attach(label, { body: await shotWithBoxes(page, failing), contentType: "image/png" });
    }
    const described = failing.map(describe);
    if (options.gate) expect.soft(described, `layout findings of ${popup.name} at ${label}`).toEqual([]);
    else if (described.length) {
      info.annotations.push({ type: "reported", description: `${label}: ${described.length} findings:\n${described.join("\n")}` });
    }
  };
  for (const [index, size] of sizes.entries()) {
    const label = size.textScale ? `${size.name}, text at ${Math.round(size.textScale * 100)}%` : size.name;
    if (size !== first) await page.setViewportSize({ width: size.width, height: size.height });
    await tellEnvironment(page, size);
    // A page may lay out anew for this size, like the year's calendar, so
    // what opens the popup is found once that is done.
    if (size !== first || size.textScale) await settle(page);
    // A dialog opens once and keeps to the middle of the window. A menu
    // stays open as the window changes, as when a phone turns, and is
    // measured so. A phone's text may grow meanwhile too, as Android tells
    // the page, while a desktop's grows only in Settings, which closes the
    // menu. Then it closes and a card leaves with the pointer, and each
    // opens again where this size puts what opened it.
    if (size !== first && popup.placed) {
      if (popup.placed === "trigger") {
        if (options.phone || size.textScale === sizes[index - 1].textScale) {
          await judge(size, `${label}, kept open as the window changed`, (await measure(size)).failing);
        }
        await page.keyboard.press("Escape");
      } else await page.mouse.move(0, 0);
      await page.locator(root).first().waitFor({ state: "hidden" });
    }
    if (size === first || popup.placed) await popup.open(page);
    // Some open by themselves once their page has loaded.
    await page.locator(root).first().waitFor();
    await page.evaluate(scrollPopup, { selector: root, end: false });
    await settle(page);
    const top = await measure(size);
    expect.soft(top.texts, `${popup.name} open at ${label}`).toBeGreaterThan(0);
    await judge(size, label, top.failing);
    // A popup taller than the window is measured again at its end.
    if (await page.evaluate(scrollPopup, { selector: root, end: true })) {
      await settle(page);
      await judge(size, `${label}, at its end`, (await measure(size)).failing);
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
