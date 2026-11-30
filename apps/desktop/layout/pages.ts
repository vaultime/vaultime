// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { expect, type Page, type TestInfo } from "@playwright/test";
import { probe, type Finding } from "./probe";

export interface Size {
  name: string;
  width: number;
  height: number;
}

/** The window presets of the core and the smallest free window, as `constants.rs` has them. */
export const DESKTOP_SIZES: Size[] = [
  { name: "free minimum", width: 900, height: 600 },
  { name: "compact", width: 1024, height: 640 },
  { name: "standard", width: 1280, height: 800 },
  { name: "large", width: 1536, height: 960 },
  { name: "extra large", width: 1920, height: 1200 },
];

/** A small Android phone and a common one, in dp. */
export const PHONE_SIZES: Size[] = [
  { name: "small phone", width: 360, height: 780 },
  { name: "phone", width: 412, height: 915 },
];

/** The sample data each page opens with. */
export const DESKTOP_STATES = ["mock=fictional"];
export const PHONE_STATES = ["mock=fictional&android=1"];

/**
 * Whether findings on a phone fail. The phone pages are the desktop shell
 * until the phone layout of Android step 3, so until then they only report.
 */
export const PHONE_GATE = false;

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
// page that needs more says so.
const MAX_SCROLL_STEPS = 10;
// Each step scrolls by this share of a screen, so lines at the fold count.
const SCROLL_SHARE = 0.9;
const STILL = "*, *::before, *::after { transition: none !important; animation: none !important; caret-color: transparent !important }";
const BOX_COLOR = "#ff3b5c";

/** Waits two frames, so a scroll has been told, then until the document stops changing. */
async function settle(page: Page) {
  await page.evaluate(
    ({ quiet, max }) =>
      new Promise<void>((resolve) => {
        requestAnimationFrame(() =>
          requestAnimationFrame(() => {
            let timer = setTimeout(done, quiet);
            const limit = setTimeout(done, max);
            const observer = new MutationObserver(() => {
              clearTimeout(timer);
              timer = setTimeout(done, quiet);
            });
            observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
            function done() {
              observer.disconnect();
              clearTimeout(timer);
              clearTimeout(limit);
              resolve();
            }
          }),
        );
      }),
    { quiet: QUIET_MS, max: SETTLE_MAX_MS },
  );
}

/**
 * Scrolls the marked areas, the page's own to a step or the others to their
 * end, and waits until the page took it in: each area told of its scroll,
 * then a few rounds of the page's task queue without a change. React
 * queues the renders a scroll starts on that same queue, so they have run
 * by then, and nothing waits for a quiet spell that a scroll seldom needs.
 */
async function scrollAndSettle(page: Page, which: "page" | "other", step = 0) {
  await page.evaluate(
    ({ which, step, share, rounds, max }) =>
      new Promise<void>((resolve) => {
        let changed = false;
        let calm = 0;
        let unheard = 0;
        const observer = new MutationObserver(() => (changed = true));
        observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
        const limit = setTimeout(done, max);
        const queue = new MessageChannel();
        queue.port1.onmessage = () => {
          calm = changed ? 0 : calm + 1;
          changed = false;
          if (calm >= rounds) done();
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
        function done() {
          observer.disconnect();
          clearTimeout(limit);
          queue.port1.close();
          resolve();
        }
      }),
    { which, step, share: SCROLL_SHARE, rounds: SCROLL_QUIET_ROUNDS, max: SETTLE_MAX_MS },
  );
}

/**
 * Opens a sample page still: a fixed clock, no motion, its text there, and
 * fonts, pictures and data in. Returns what it logged as errors.
 */
async function openStill(page: Page, path: string, text: string) {
  const errors: string[] = [];
  // Loads still on their way. Waiting for none beats waiting for the network
  // to stay silent, which costs half a second on every page.
  let loading = 0;
  page.on("request", () => loading++);
  page.on("requestfinished", () => loading--);
  page.on("requestfailed", () => loading--);
  page.on("pageerror", (error) => errors.push(String(error)));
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
      await settle(page);
    }
    await checkSize(page, info, size, options);
  }
  expect.soft(errors, "errors the page logged").toEqual([]);
}

/** Probes the open page at the size it has. */
async function checkSize(page: Page, info: TestInfo, size: Size, options: { phone: boolean; gate: boolean }) {
  const needed = await markScrollers(page);
  const steps = Math.min(needed, MAX_SCROLL_STEPS);
  if (needed > steps) info.annotations.push({ type: "partly measured", description: `${size.name}: the first ${steps} of ${needed} screens` });
  const found = new Map<string, Finding>();
  const measure = async (screen: string) => {
    const { findings } = await page.evaluate(probe, { phone: options.phone });
    const fresh = findings.filter((finding) => !found.has(describe(finding)));
    for (const finding of fresh) found.set(describe(finding), finding);
    const failing = fresh.filter((finding) => !finding.allowed);
    if (failing.length) await info.attach(`${size.name}, ${screen}`, { body: await shotWithBoxes(page, failing), contentType: "image/png" });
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
  await info.attach(`${size.name}, findings`, { body: JSON.stringify(all, null, 2), contentType: "application/json" });
  const failing = all.filter((finding) => !finding.allowed).map(describe);
  if (options.gate) expect.soft(failing, `layout findings at ${size.name}, each with an exception or a fix`).toEqual([]);
  else if (failing.length) info.annotations.push({ type: "reported", description: `${size.name}: ${failing.length} findings:\n${failing.join("\n")}` });
}

/** The sizes starting at the nth, so each size is the first a page opens at for some page. */
export const startingAt = (sizes: Size[], n: number) => sizes.map((_, i) => sizes[(i + n) % sizes.length]);

/** A sample path with its state. */
export const withState = (path: string, state: string) => `${path}${path.includes("?") ? "&" : "?"}${state}`;
