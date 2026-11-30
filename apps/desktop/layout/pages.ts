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
// A page has settled once its document stayed unchanged this long, as a bar
// that takes a fill when the page scrolls gets it a render later.
const QUIET_MS = 150;
// It waits at most this long for that.
const SETTLE_MAX_MS = 3000;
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

/** Opens a sample page still: a fixed clock, no motion, data and fonts in. Returns what it logged as errors. */
async function openStill(page: Page, path: string) {
  const errors: string[] = [];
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
  await page.waitForLoadState("networkidle");
  await page.addStyleTag({ content: STILL });
  await page.evaluate(() => document.fonts.ready);
  await settle(page);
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
 * Opens a sample page, probes it screen by screen through its scroll area and
 * judges what it finds: findings without an exception fail where `gate` says
 * so and are only reported otherwise. Errors the page logs always fail.
 */
export async function checkPage(page: Page, info: TestInfo, path: string, options: { phone: boolean; gate: boolean }) {
  const errors = await openStill(page, path);
  const needed = await markScrollers(page);
  const steps = Math.min(needed, MAX_SCROLL_STEPS);
  if (needed > steps) info.annotations.push({ type: "partly measured", description: `the first ${steps} of ${needed} screens` });
  const found = new Map<string, Finding>();
  const measure = async (screen: string) => {
    const { findings } = await page.evaluate(probe, { phone: options.phone });
    const fresh = findings.filter((finding) => !found.has(describe(finding)));
    for (const finding of fresh) found.set(describe(finding), finding);
    const failing = fresh.filter((finding) => !finding.allowed);
    if (failing.length) await info.attach(screen, { body: await shotWithBoxes(page, failing), contentType: "image/png" });
  };
  for (let step = 0; step < steps; step++) {
    if (step > 0) {
      await page.evaluate(
        ({ step, share }) => {
          const scroller = document.querySelector("[data-layout-scroller=page]");
          if (scroller) scroller.scrollTop = step * scroller.clientHeight * share;
        },
        { step, share: SCROLL_SHARE },
      );
      await settle(page);
    }
    await measure(`screen ${step + 1}`);
  }
  // The other scroll areas, like the rail's list, once at their end.
  const others = await page.evaluate(() => {
    const areas = document.querySelectorAll("[data-layout-scroller=other]");
    areas.forEach((area) => (area.scrollTop = area.scrollHeight));
    return areas.length;
  });
  if (others) {
    await settle(page);
    await measure("other scroll areas at their end");
  }
  const all = [...found.values()];
  await info.attach("findings", { body: JSON.stringify(all, null, 2), contentType: "application/json" });
  const failing = all.filter((finding) => !finding.allowed).map(describe);
  if (options.gate) expect.soft(failing, "layout findings, each with an exception or a fix").toEqual([]);
  else if (failing.length) info.annotations.push({ type: "reported", description: `${failing.length} findings:\n${failing.join("\n")}` });
  expect.soft(errors, "errors the page logged").toEqual([]);
}

/** A sample path with its state. */
export const withState = (path: string, state: string) => `${path}${path.includes("?") ? "&" : "?"}${state}`;
