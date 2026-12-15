// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/**
 * A rule of the layout probe, each a finding that fails a page: overflow,
 * also of a page a phone zooms out to fit, text clipped, overlapping or
 * shortened in a control or in text marked `data-layout-whole`, touch
 * targets under 48 dp, hover-only controls, fields and buttons stretched
 * past `STRETCH_MAX_PX` in a wide window, text below fine print, edges a
 * pixel apart, icons off center, sentences about play with too much or too
 * little room on a line, and an exception that does not read. A walk with
 * Tab finds stops without visible focus, see `focusStop`.
 */
export type Rule =
  | "page-overflow"
  | "sideways-scroll"
  | "offscreen-text"
  | "clipped-text"
  | "truncated-control"
  | "text-overlap"
  | "small-target"
  | "hover-only"
  | "stretched-control"
  | "tiny-text"
  | "near-miss"
  | "off-center"
  | "line-length"
  | "bad-allow";

/** How long a page has to stay unchanged, and the size it waits for. */
export interface SettleOptions {
  /**
   * The window size the check asked for, which the page waits to have, as
   * media queries see it. `innerWidth` grows where a phone zooms out to a
   * page wider than its screen, and an element's own width leaves out a
   * scroll bar.
   */
  width: number;
  height: number;
  /** How long the document has to stay unchanged, also after the last of those frames, in milliseconds. */
  quietMs: number;
  /** How many frames the browser draws it has to stay unchanged for as well. */
  quietFrames: number;
  /** How long it waits for the browser to draw each of them, in milliseconds. */
  updateMaxMs: number;
  /** How long the document may keep changing, and the window take to have the size, in milliseconds. */
  maxMs: number;
}

/**
 * Whether the window took the asked size, whether the browser drew each
 * frame the settle waited for, and whether the document then stopped changing.
 */
export interface Settled {
  sized: boolean;
  drawn: boolean;
  settled: boolean;
}

/**
 * Waits in the page until the window has the size the check asked for, then
 * until the document stayed unchanged for `quietFrames` frames and for
 * `quietMs`, counted again from the last of those frames. A busy machine
 * lets a new size reach the page a few frames after the call that set it,
 * and a shape that an observer of a size picks comes a frame and a render
 * after that, so neither a timer alone nor frames alone see it coming.
 *
 * The frames are those the browser draws, each told by an observer of a
 * size, which runs in the frame with the page's own. Playwright's clock puts
 * a timer in place of `requestAnimationFrame`, which ran on while WebKit
 * held its frame back, so the page was measured before its observers ran.
 * WebKit on a busy runner held a frame back for seconds while the page sat
 * idle, so `maxMs` counts only how long the document keeps changing, each
 * change the time since the one before, `quietMs` at most, and each frame
 * the settle waits for alone has `updateMaxMs`.
 */
export function settled(options: SettleOptions): Promise<Settled> {
  return new Promise((resolve) => {
    const size = matchMedia(`(width: ${options.width}px) and (height: ${options.height}px)`);
    const started = performance.now();
    let sized = size.matches;
    let frames = 0;
    let changing = 0;
    let changedAt = started;
    let still = setTimeout(calm, options.quietMs);
    // Runs while the settle waits for a frame alone.
    let held: ReturnType<typeof setTimeout> | undefined;
    let watch: ResizeObserver | undefined;
    // Asks for the next frame outside an observer's call, where the browser would report a loop of observers.
    const next = new MessageChannel();
    next.port1.onmessage = ask;
    const observer = new MutationObserver(changed);
    observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
    ask();

    function ask() {
      watch = new ResizeObserver(drew);
      watch.observe(document.documentElement);
    }
    function drew() {
      watch?.disconnect();
      next.port2.postMessage(null);
      if (!sized) {
        if (size.matches) look();
      } else if (++frames === options.quietFrames) {
        go();
        restart();
      } else if (held) wait();
    }
    function changed() {
      const now = performance.now();
      changing += Math.min(now - changedAt, options.quietMs);
      changedAt = now;
      if (changing > options.maxMs) return done(false);
      go();
      frames = 0;
      restart();
    }
    // The document stayed unchanged for quietMs.
    function calm() {
      if (!sized) {
        // Looks again after quietMs while the window lacks the size.
        if (size.matches) look();
        else if (performance.now() - started > options.maxMs) done(false);
        else restart();
      } else if (frames >= options.quietFrames) done(true);
      else wait();
    }
    function wait() {
      clearTimeout(held);
      held = setTimeout(() => done(false, false), options.updateMaxMs);
    }
    function go() {
      clearTimeout(held);
      held = undefined;
    }
    function look() {
      sized = true;
      frames = 0;
      restart();
    }
    function restart() {
      clearTimeout(still);
      still = setTimeout(calm, options.quietMs);
    }
    function done(calmed: boolean, drawn = true) {
      observer.disconnect();
      watch?.disconnect();
      next.port1.close();
      clearTimeout(still);
      clearTimeout(held);
      resolve({ sized, drawn, settled: sized && drawn && calmed });
    }
  });
}

/** The areas the scroll settle scrolls, and how long it waits for the page to take it in. */
export interface ScrollOptions {
  /** The page's own area, scrolled `step` times `share` of a screen, or the others, scrolled to their end. */
  which: "page" | "other";
  step: number;
  share: number;
  /** How many rounds of the task queue have to go by without a change. */
  quietRounds: number;
  /** How long the page may take to hear of its scroll, in milliseconds. */
  updateMaxMs: number;
  /** How long it may keep changing once it heard of it, in milliseconds. */
  maxMs: number;
}

/** Whether every area scrolled heard of it, and whether the document then stopped changing. */
export interface Scrolled {
  heard: boolean;
  settled: boolean;
}

/**
 * Scrolls the areas marked `data-layout-scroller` and waits in the page
 * until it took the scroll in: each area told of its scroll, then
 * `quietRounds` rounds of the page's task queue without a change. React
 * queues the renders a scroll starts on that same queue, so they have run
 * by then, and nothing waits for a quiet spell that a scroll seldom needs.
 * A browser tells a page of a scroll only in its next rendering update,
 * which WebKit on a busy runner held back for over 3 s while the page sat
 * idle, so `maxMs` counts from when the page heard of it, and the wait
 * before has `updateMaxMs` of its own.
 */
export function scrolled(options: ScrollOptions): Promise<Scrolled> {
  return new Promise((resolve) => {
    let changed = false;
    let calm = 0;
    let unheard = 0;
    const observer = new MutationObserver(() => (changed = true));
    observer.observe(document.documentElement, { subtree: true, childList: true, attributes: true, characterData: true });
    let limit = setTimeout(() => done(false), options.updateMaxMs);
    const queue = new MessageChannel();
    queue.port1.onmessage = () => {
      calm = changed ? 0 : calm + 1;
      changed = false;
      if (calm >= options.quietRounds) done(true);
      else queue.port2.postMessage(null);
    };
    const drain = () => {
      clearTimeout(limit);
      limit = setTimeout(() => done(false), options.maxMs);
      requestAnimationFrame(() => queue.port2.postMessage(null));
    };
    for (const area of document.querySelectorAll(`[data-layout-scroller=${options.which}]`)) {
      const before = area.scrollTop;
      area.scrollTop = options.which === "page" ? options.step * area.clientHeight * options.share : area.scrollHeight;
      if (area.scrollTop === before) continue;
      unheard++;
      // Runs after the page's own listeners, so the renders they start are queued.
      area.addEventListener("scroll", () => --unheard || drain(), { once: true });
    }
    if (!unheard) drain();
    function done(quiet: boolean) {
      observer.disconnect();
      clearTimeout(limit);
      queue.port1.close();
      resolve({ heard: unheard === 0, settled: quiet });
    }
  });
}

/** A box in window pixels. */
export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface Finding {
  rule: Rule;
  detail: string;
  /** A short path to the element, for finding it in the source. */
  path: string;
  box: Box | null;
  /**
   * The reason of the exception that allows it, written in the source as
   * `data-layout-allow="<rule> -- <reason>"`, else null.
   */
  allowed: string | null;
}

export interface ProbeOptions {
  /** Checks the rules of a phone too: touch targets and the smallest text. */
  phone: boolean;
  /** The text size of the phone, so small text counts at the size the page gave it. */
  textScale?: number;
  /** Measures only what is inside the first element this selector finds, like an open popup. */
  root?: string;
  /**
   * The window width the check asked for. A phone zooms out to a page wider
   * than its screen and lays it out that wide, so nothing inside overflows
   * and only this width shows how much wider it got.
   */
  width?: number;
}

export interface ProbeResult {
  findings: Finding[];
  /** How many runs of text it measured. */
  texts: number;
}

/** What the walk with Tab met at a stop: nothing focused, the first stop again, or a control and whether its focus shows. */
export type FocusStop = null | "again" | { name: string; shows: boolean };

/**
 * Whether the focused element shows its focus: the control, what it holds
 * and the boxes just around it look different once it loses the focus. Only
 * what draws counts: an outline or a border with a width and a color, a
 * shadow with a size and a color, a fill, the text's color and lines, and
 * the opacity. It marks the element with `mark` and gives the focus back,
 * so Tab goes on from there in every engine. It runs inside the page and is
 * sent there as source, so it keeps every helper inside.
 */
export function focusStop(mark: string): FocusStop {
  // Boxes inside and around the control that may show its focus.
  const INSIDE = 40;
  const AROUND = 3;
  const el = document.activeElement;
  if (!(el instanceof HTMLElement) || el === document.body) return null;
  if (el.hasAttribute(mark)) return "again";

  const alphaOf = (color: string) => {
    if (color === "transparent") return 0;
    const raw = color.match(/\/\s*([\d.]+%?)\s*\)$/)?.[1] ?? color.match(/^rgba\(.*,\s*([\d.]+)\)$/)?.[1];
    if (!raw) return 1;
    return raw.endsWith("%") ? parseFloat(raw) / 100 : parseFloat(raw);
  };
  // The shadows of a list, split at the commas outside a color's brackets.
  const shadowsOf = (value: string) => {
    const shadows: string[] = [];
    let depth = 0;
    let start = 0;
    [...value].forEach((char, index) => {
      if (char === "(") depth++;
      else if (char === ")") depth--;
      else if (char === "," && depth === 0) {
        shadows.push(value.slice(start, index));
        start = index + 1;
      }
    });
    shadows.push(value.slice(start));
    return shadows.map((shadow) => shadow.trim());
  };
  const drawnShadow = (shadow: string) => {
    if (shadow === "none") return false;
    const color = shadow.match(/[a-z-]+\([^)]*\)|transparent/)?.[0] ?? "";
    const lengths = [...shadow.replace(color, "").matchAll(/-?[\d.]+px/g)].map((length) => parseFloat(length[0]));
    return alphaOf(color) > 0 && lengths.some((length) => length !== 0);
  };
  const looks = (style: CSSStyleDeclaration) => {
    const parts: string[] = [];
    if (style.outlineStyle !== "none" && parseFloat(style.outlineWidth) > 0 && alphaOf(style.outlineColor) > 0) {
      parts.push(`outline ${style.outlineStyle} ${style.outlineWidth} ${style.outlineColor} ${style.outlineOffset}`);
    }
    for (const side of ["top", "right", "bottom", "left"]) {
      const width = parseFloat(style.getPropertyValue(`border-${side}-width`));
      const color = style.getPropertyValue(`border-${side}-color`);
      if (width > 0 && style.getPropertyValue(`border-${side}-style`) !== "none" && alphaOf(color) > 0) {
        parts.push(`border ${side} ${width} ${color}`);
      }
    }
    parts.push(`shadow ${shadowsOf(style.boxShadow).filter(drawnShadow).join(", ")}`);
    parts.push(`fill ${alphaOf(style.backgroundColor) > 0 ? style.backgroundColor : "none"}`);
    parts.push(`text ${style.color} ${style.textDecorationLine} ${style.opacity}`);
    return parts.join("|");
  };
  const near: Element[] = [el, ...[...el.querySelectorAll("*")].slice(0, INSIDE)];
  for (let node = el.parentElement, up = 0; node && up < AROUND; node = node.parentElement, up++) near.push(node);
  const look = () =>
    near
      .flatMap((node) => [
        getComputedStyle(node),
        // A box before or after it draws only with content.
        ...(["::before", "::after"] as const)
          .map((pseudo) => getComputedStyle(node, pseudo))
          .filter((style) => style.content !== "none" && style.content !== "normal"),
      ])
      .map(looks)
      .join("\n");

  const focused = look();
  el.blur();
  const shows = focused !== look();
  el.setAttribute(mark, "");
  el.focus({ preventScroll: true });
  const name = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, INSIDE);
  const path = [el, el.parentElement, el.parentElement?.parentElement]
    .filter((node): node is HTMLElement => node !== null && node !== undefined)
    .map((node) => node.tagName.toLowerCase())
    .join(" < ");
  return { name: `${name || el.tagName.toLowerCase()} (${path})`, shows };
}

/**
 * Measures the page as the window shows it now. It runs inside the page and
 * is sent there as source, so it imports nothing and keeps every helper and
 * value inside.
 */
export function probe(options: ProbeOptions): ProbeResult {
  // How far text may poke out of a box that clips it, for rounding.
  const EDGE_SLACK_PX = 1.5;
  // How much wider than the window a page may lay out, as its widths round a fraction up.
  const WIDTH_SLACK_PX = 1;
  // Boxes whose right edges lie this close reach as far.
  const REACH_SLACK_PX = 0.5;
  // A line's text box is taller than a tight line, so a box that clips it
  // above and below may cut this share of the font size without cutting ink.
  const LINE_SLACK_SHARE = 0.25;
  // Text covering this share of other text counts as on top of it.
  const OVERLAP_SHARE = 0.25;
  // Where along a line it is tested for being on top, as shares of its width.
  const PROBE_POINTS = [0.15, 0.5, 0.85];
  // Nearly transparent counts as not shown.
  const SHOWN_OPACITY = 0.05;
  // A fill at least this opaque hides the text under it.
  const COVER_OPACITY = 0.5;
  // Android asks for touch targets of 48 dp.
  const TARGET_MIN_PX = 48;
  // Layout keeps fractions of a pixel, so a box made 48px wide may measure a hair under.
  const TARGET_SLACK_PX = 0.5;
  // How far inside its edges a control is tested for touches a neighbor takes.
  const TOUCH_PROBE_INSET_PX = 3;
  // From Material's expanded width up, a field or a button keeps to the
  // width of a sheet rather than stretching across the window.
  const EXPANDED_WIDTH_PX = 840;
  const STRETCH_MAX_PX = 640;
  const STRETCHABLE =
    "input:not([type=checkbox],[type=radio],[type=range],[type=color],[type=hidden]),textarea,select,[role=combobox],[data-slot=button]";
  const TINY_TEXT_PX = 11;
  // Text an exception lets stay smaller never goes below this, so a box that
  // shrinks cannot take it out of reach. The year's weekday letters keep to it.
  const TINY_TEXT_FLOOR_PX = 9;
  // Sentences about play that wrap read best with room for this many
  // characters on a line, counted at the size the page gave them. Display
  // sentences from this size up may wrap shorter, as headlines do.
  const MEASURE_MIN_CH = 20;
  const MEASURE_MAX_CH = 75;
  const DISPLAY_PX = 20;
  // The face of those sentences.
  const PROSE_FONT = "Newsreader";
  // Edges this far apart look like they were meant to line up and missed.
  const NEAR_MISS_MIN_PX = 0.5;
  const NEAR_MISS_MAX_PX = 3;
  // Blocks at most this far apart, one above the other, are neighbors.
  const STACK_GAP_PX = 48;
  // Rects this close in height are on one line.
  const LINE_PX = 2;
  // Items of one row at most this far apart, whose centers miss each other.
  const ROW_GAP_PX = 32;
  const ROW_MIN_OFF_PX = 1;
  const ROW_MAX_OFF_PX = 4;
  // Icons of this size beside a label at most this far to their right.
  const ICON_MIN_PX = 6;
  const ICON_MAX_PX = 40;
  const ICON_GAP_PX = 16;
  const ICON_ROW_PX = 8;
  const ICON_MIN_OFF_PX = 1.5;
  const ICON_MAX_OFF_PX = 6;
  // A mark's seal sits on the middle of its sentence's capitals, and its
  // number on the middle of its ring, both within this.
  const SEAL_OFF_MAX_PX = 0.5;
  // Percentages of font-stretch by the keywords a canvas takes.
  const STRETCH_KEYWORDS: Record<string, CanvasFontStretch> = {
    "50%": "ultra-condensed",
    "62.5%": "extra-condensed",
    "75%": "condensed",
    "87.5%": "semi-condensed",
    "100%": "normal",
    "112.5%": "semi-expanded",
    "125%": "expanded",
    "150%": "extra-expanded",
    "200%": "ultra-expanded",
  };
  // How far out a block's alignment is looked for through wrappers it fills.
  const ANCHOR_DEPTH = 4;
  const ALLOW = "data-layout-allow";
  const RULES: Rule[] = [
    "page-overflow",
    "sideways-scroll",
    "offscreen-text",
    "clipped-text",
    "truncated-control",
    "text-overlap",
    "small-target",
    "hover-only",
    "stretched-control",
    "tiny-text",
    "near-miss",
    "off-center",
  ];
  const GROUPS = ".panel,[data-slot=card],[data-slot=dialog-content],section,aside,nav,header,footer,dialog";
  const CONTROLS = "button,[role=button],[role=tab],[role=menuitem],[role=menuitemradio],[role=option],[role=radio]";
  const TARGETS =
    "button,a[href],input,select,textarea,[role=button],[role=tab],[role=switch],[role=radio],[role=checkbox],[role=menuitem],[role=option]";

  interface Rect {
    left: number;
    top: number;
    right: number;
    bottom: number;
    width: number;
    height: number;
  }
  interface Run {
    el: Element;
    text: string;
    rects: Rect[];
    /** The parts of the rects its scroll areas and the window show. */
    shown: Rect[];
    /** Whether all of it shows, so its edges and middle can be judged. */
    whole: boolean;
    box: Rect;
    onTop: boolean;
  }

  const width = window.innerWidth;
  const height = window.innerHeight;
  const findings: Finding[] = [];
  const styles = new Map<Element, CSSStyleDeclaration>();
  const css = (el: Element) => {
    let style = styles.get(el);
    if (!style) {
      style = getComputedStyle(el);
      styles.set(el, style);
    }
    return style;
  };

  function pathOf(el: Element | null) {
    const parts: string[] = [];
    for (let node = el; node && parts.length < 4; node = node.parentElement) {
      let part = node.tagName.toLowerCase();
      const slot = node.getAttribute("data-slot");
      const label = node.getAttribute("aria-label");
      if (slot) part += `[${slot}]`;
      else if (label) part += `[${label.slice(0, 24)}]`;
      else if (typeof node.className === "string" && node.className.trim()) {
        part += "." + node.className.trim().split(/\s+/).slice(0, 2).join(".");
      }
      parts.unshift(part);
    }
    return parts.join(" > ");
  }

  /** The rules and the reason of an exception, or null where it has no reason. */
  function parseAllow(value: string) {
    const split = value.indexOf("--");
    const reason = split < 0 ? "" : value.slice(split + 2).trim();
    if (!reason) return null;
    return { rules: value.slice(0, split).split(",").map((rule) => rule.trim()), reason };
  }

  /** The reason of an exception on `el` or around it that allows `rule`. */
  function allowOf(el: Element | null | undefined, rule: Rule) {
    for (let node = el?.closest(`[${ALLOW}]`); node; node = node.parentElement?.closest(`[${ALLOW}]`)) {
      const allow = parseAllow(node.getAttribute(ALLOW) ?? "");
      if (allow?.rules.includes(rule)) return allow.reason;
    }
    return null;
  }

  function add(rule: Rule, el: Element | null, detail: string, rect?: Rect, also?: Element) {
    const r = rect ?? el?.getBoundingClientRect();
    const box = r ? { x: Math.round(r.left), y: Math.round(r.top), w: Math.round(r.width), h: Math.round(r.height) } : null;
    const allowed = rule === "bad-allow" ? null : (allowOf(el, rule) ?? allowOf(also, rule));
    findings.push({ rule, detail, path: pathOf(el), box, allowed });
  }

  let inkCanvas: CanvasRenderingContext2D | null = null;
  /**
   * How far the ink of `text` in the font of `el` reaches above and below
   * its baseline, times `scale`, as a drawing's text grows with the drawing.
   */
  function ink(el: Element, text: string, scale = 1): { ascent: number; descent: number } {
    inkCanvas ??= document.createElement("canvas").getContext("2d");
    if (!inkCanvas) return { ascent: 0, descent: 0 };
    const style = css(el);
    inkCanvas.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
    inkCanvas.fontStretch = STRETCH_KEYWORDS[style.fontStretch] ?? "normal";
    const metrics = inkCanvas.measureText(text);
    return { ascent: metrics.actualBoundingBoxAscent * scale, descent: metrics.actualBoundingBoxDescent * scale };
  }

  /** Whether `el` shows: the engine draws it, nothing hides it and it has a size. */
  function shown(el: Element, size?: Rect) {
    // The engine knows content it skips, like that of a closed details. It
    // calls a box without a box of its own hidden, so its parent answers.
    let boxed: Element | null = el;
    while (boxed && css(boxed).display === "contents") boxed = boxed.parentElement;
    const check = (boxed as Element & { checkVisibility?: (options: object) => boolean } | null)?.checkVisibility;
    if (check && !check.call(boxed, { opacityProperty: true, visibilityProperty: true, contentVisibilityAuto: true })) return false;
    // Visibility is inherited, so the element's own value is the one that counts.
    if (css(el).visibility !== "visible") return false;
    for (let node: Element | null = el; node; node = node.parentElement) {
      const style = css(node);
      if (style.display === "none" || parseFloat(style.opacity) < SHOWN_OPACITY || node.hasAttribute("inert")) return false;
    }
    // A box of a pixel holds text only for screen readers. One without a box
    // of its own shows its text where the text is.
    const box = css(el).display === "contents" && size ? size : el.getBoundingClientRect();
    return box.width > 1 && box.height > 1;
  }

  const hides = (value: string) => value === "hidden" || value === "clip";
  const scrolls = (value: string) => value === "auto" || value === "scroll";
  /** Whether `el` scrolls sideways now. A box that scrolls up and down reports so for the sides too. */
  const scrollsSideways = (el: Element) => scrolls(css(el).overflowX) && el.scrollWidth > el.clientWidth + 1;
  const area = (r: Rect) => Math.max(0, r.width) * Math.max(0, r.height);
  function cut(r: Rect, by: Rect): Rect | null {
    const left = Math.max(r.left, by.left);
    const top = Math.max(r.top, by.top);
    const right = Math.min(r.right, by.right);
    const bottom = Math.min(r.bottom, by.bottom);
    return right - left > 0.5 && bottom - top > 0.5 ? { left, top, right, bottom, width: right - left, height: bottom - top } : null;
  }

  /** What the window and every box from `el` out that clips or scrolls let show. */
  function windowOf(el: Element): Rect {
    let frame: Rect = { left: 0, top: 0, right: width, bottom: height, width, height };
    for (let node: Element | null = el; node && node !== document.documentElement; node = node.parentElement) {
      const style = css(node);
      if (style.overflowX === "visible" && style.overflowY === "visible") continue;
      frame = cut(frame, node.getBoundingClientRect()) ?? { ...frame, right: frame.left, bottom: frame.top, width: 0, height: 0 };
    }
    return frame;
  }

  /** The opacity of a computed color, in any of the notations engines give. */
  function alphaOf(color: string) {
    if (color === "transparent") return 0;
    const inner = color.slice(color.indexOf("(") + 1, color.lastIndexOf(")"));
    const slash = inner.split("/");
    const parts = inner.split(",");
    const alpha = slash.length > 1 ? slash[1] : color.startsWith("rgba") || color.startsWith("hsla") ? parts[3] : undefined;
    if (alpha === undefined) return 1;
    return alpha.trim().endsWith("%") ? parseFloat(alpha) / 100 : parseFloat(alpha);
  }

  /** Whether what hides `el` at a point sits in a box that sticks to the edge of its scroll area. */
  function hiddenBySticky(x: number, y: number, el: Element) {
    for (const hit of document.elementsFromPoint(x, y)) {
      if (hit === el || el.contains(hit) || hit.contains(el)) return false;
      const style = css(hit);
      if (alphaOf(style.backgroundColor) > COVER_OPACITY || style.backgroundImage !== "none") {
        // Lines inside that bar overlap where they stand.
        for (let node: Element | null = hit; node; node = node.parentElement) {
          if (css(node).position === "sticky") return !node.contains(el);
        }
        return false;
      }
    }
    return false;
  }

  /**
   * Whether `el` is on top at a point: going down from the topmost box there,
   * `el` or its own boxes come before anything with a fill that hides it.
   */
  function onTopAt(x: number, y: number, el: Element) {
    for (const hit of document.elementsFromPoint(x, y)) {
      if (hit === el || el.contains(hit) || hit.contains(el)) return true;
      const style = css(hit);
      if (alphaOf(style.backgroundColor) > COVER_OPACITY || style.backgroundImage !== "none") return false;
    }
    return false;
  }

  const box = (left: number, top: number, right: number, bottom: number): Rect => ({
    left,
    top,
    right,
    bottom,
    width: Math.max(0, right - left),
    height: Math.max(0, bottom - top),
  });

  /**
   * A box as far as the boxes around it let it show: one that hides what
   * overflows cuts it at its edge, one that scrolls at the ends of what it
   * scrolls through. Boxes outside one that scrolls cut only what it shows,
   * which scrolling moves, so each direction stops at the first that scrolls.
   */
  function clipped(el: Element, r: Rect): Rect {
    let { left, top, right, bottom } = r;
    let across = false;
    let down = false;
    for (let node = el.parentElement; node && !(across && down); node = node.parentElement) {
      const style = css(node);
      const edge = node.getBoundingClientRect();
      const x = edge.left + node.clientLeft;
      const y = edge.top + node.clientTop;
      if (!across && style.overflowX !== "visible") {
        across = style.overflowX === "auto" || style.overflowX === "scroll";
        const start = across ? x - node.scrollLeft : x;
        left = Math.max(left, start);
        right = Math.min(right, start + (across ? node.scrollWidth : node.clientWidth));
      }
      if (!down && style.overflowY !== "visible") {
        down = style.overflowY === "auto" || style.overflowY === "scroll";
        const start = down ? y - node.scrollTop : y;
        top = Math.max(top, start);
        bottom = Math.min(bottom, start + (down ? node.scrollHeight : node.clientHeight));
      }
    }
    return box(left, top, right, bottom);
  }

  /**
   * Where a touch lands on a control: its box, and a box its ::after lays over
   * it past its edges, as far as the boxes around it let that show. An input
   * takes touches on its label as well.
   */
  function touchBox(el: Element): Rect {
    const label = holder(el);
    if (label) {
      const own = el.getBoundingClientRect();
      const named = touchBox(label);
      return box(
        Math.min(own.left, named.left),
        Math.min(own.top, named.top),
        Math.max(own.right, named.right),
        Math.max(own.bottom, named.bottom),
      );
    }
    const r = el.getBoundingClientRect();
    const own = getComputedStyle(el);
    const after = getComputedStyle(el, "::after");
    // A control that clips its content clips that box too.
    const clips = own.overflowX !== "visible" || own.overflowY !== "visible";
    if (after.content === "none" || after.position !== "absolute" || own.position === "static" || clips) return clipped(el, r);
    const past = (value: string) => Math.max(0, -(parseFloat(value) || 0));
    return clipped(el, box(r.left - past(after.left), r.top - past(after.top), r.right + past(after.right), r.bottom + past(after.bottom)));
  }

  /**
   * Whether a control takes touches where it shows nothing of itself, its
   * icon or text faded out until a pointer hovers it, which a touch screen
   * never does. A bare field laid clear over a swatch shows the swatch.
   */
  function hoverOnly(el: Element) {
    if (css(el).visibility !== "visible" || css(el).pointerEvents === "none") return false;
    if (!el.textContent?.trim() && !el.querySelector("svg,img")) return false;
    let faded = false;
    for (let node: Element | null = el; node; node = node.parentElement) {
      const style = css(node);
      if (style.display === "none" || node.hasAttribute("inert")) return false;
      if (parseFloat(style.opacity) < SHOWN_OPACITY) faded = true;
    }
    const r = el.getBoundingClientRect();
    return faded && r.width > 1 && r.height > 1 && r.right > 0 && r.left < innerWidth;
  }

  /** Whether a control that shows draws nothing inside it, its icon and text all faded out until hover. */
  function showsNothing(el: Element) {
    const marks: Element[] = [...el.querySelectorAll("svg,img")];
    const walker = document.createTreeWalker(el, NodeFilter.SHOW_TEXT);
    for (let node = walker.nextNode(); node; node = walker.nextNode()) {
      if (node.textContent?.trim() && node.parentElement && shown(node.parentElement)) marks.push(node.parentElement);
    }
    const faded = (mark: Element) => {
      for (let node: Element | null = mark; node && node !== el; node = node.parentElement) {
        if (parseFloat(css(node).opacity) < SHOWN_OPACITY) return true;
      }
      return false;
    };
    return marks.length > 0 && marks.every(faded);
  }

  /** The label that holds an input, as around a swatch, which takes the input's touches. */
  function holder(el: Element): HTMLLabelElement | null {
    if (!(el instanceof HTMLInputElement)) return null;
    return [...(el.labels ?? [])].find((label) => label.contains(el)) ?? null;
  }

  /** Whether a point lies in a bar laid over the page that holds `el`, such as a top bar that sticks. */
  function inBar(el: Element, x: number, y: number) {
    for (let node: Element | null = el; node; node = node.parentElement) {
      const position = css(node).position;
      if (position !== "sticky" && position !== "fixed") continue;
      const r = node.getBoundingClientRect();
      if (x >= r.left && x <= r.right && y >= r.top && y <= r.bottom) return true;
    }
    return false;
  }

  /**
   * Another control whose box laid past its edges takes touches on this one's
   * own box, as a row's box over the foot of the row above, else null. Under
   * a bar laid over the page, the bar takes them anyway.
   */
  function takenBy(el: Element): Element | null {
    // Only where it can show: inside the box it scrolls in, not past its edge.
    let scroller: Element | null = el.parentElement;
    while (scroller && !/auto|scroll/.test(css(scroller).overflowY + css(scroller).overflowX)) scroller = scroller.parentElement;
    const r = el.getBoundingClientRect();
    const inset = Math.min(TOUCH_PROBE_INSET_PX, r.width / 2, r.height / 2);
    const points = [
      [r.left + r.width / 2, r.top + r.height / 2],
      [r.left + r.width / 2, r.top + inset],
      [r.left + r.width / 2, r.bottom - inset],
      [r.left + inset, r.top + r.height / 2],
      [r.right - inset, r.top + r.height / 2],
    ];
    for (const [x, y] of points) {
      if (x < 0 || y < 0 || x > innerWidth || y > innerHeight) continue;
      const owner = document.elementFromPoint(x, y)?.closest(`${TARGETS},label`);
      if (!owner || owner === el || owner.contains(el) || el.contains(owner) || owner === holder(el)) continue;
      if (scroller && !scroller.contains(owner)) continue;
      if (inBar(owner, x, y)) continue;
      const theirs = owner.getBoundingClientRect();
      if (x < theirs.left || x > theirs.right || y < theirs.top || y > theirs.bottom) return owner;
    }
    return null;
  }

  /**
   * The box that widens the page most: the one that reaches furthest right,
   * as far as the boxes around it that clip or scroll let it, and of those
   * that reach as far the innermost, so a popup names itself rather than
   * what places it. Boxes fixed to the window widen nothing, as they only
   * grow with the window a phone zoomed out to.
   */
  function furthestRight(): { el: Element; rect: Rect; reach: number } | null {
    let far: { el: Element; rect: Rect; reach: number } | null = null;
    for (const el of document.body.querySelectorAll("*")) {
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0 && rect.height <= 0) continue;
      let reach: number | null = rect.right;
      for (let node: Element | null = el; node && node !== document.body && reach !== null; node = node.parentElement) {
        if (css(node).position === "fixed") reach = null;
        else if (node !== el && css(node).overflowX !== "visible") reach = Math.min(reach, node.getBoundingClientRect().right);
      }
      if (reach === null) continue;
      const further = !far || reach > far.reach + REACH_SLACK_PX;
      if (further || (far && reach >= far.reach - REACH_SLACK_PX && far.el.contains(el))) far = { el, rect, reach };
    }
    return far;
  }

  function measure(): ProbeResult {
    const scope = options.root ? document.querySelector(options.root) : document.body;
    if (!scope) return { findings, texts: 0 };
    // An exception names known rules and says why.
    for (const el of document.querySelectorAll(`[${ALLOW}]`)) {
      const value = el.getAttribute(ALLOW) ?? "";
      const allow = parseAllow(value);
      if (!allow || allow.rules.some((rule) => !RULES.includes(rule as Rule))) {
        add("bad-allow", el, `"${value}" needs known rules, then -- and the reason`);
      }
    }

    // The page itself never lays out wider than the window, and a box inside
    // it scrolls sideways only when it is a strip meant to. A page wider than
    // a phone's screen makes the phone zoom out and lay it out that wide, so
    // its width shows against the width asked for, not against the window.
    const root = document.scrollingElement ?? document.documentElement;
    const overflow = root.scrollWidth - root.clientWidth;
    const asked = options.width;
    const widened = asked === undefined ? 0 : Math.max(innerWidth, root.scrollWidth) - asked;
    if (Math.max(overflow, widened) > WIDTH_SLACK_PX) {
      const zoomed = asked !== undefined && widened > WIDTH_SLACK_PX;
      const edge = zoomed ? asked : root.clientWidth;
      const wider = zoomed ? `${widened}px wider than the ${edge}px window` : `${overflow}px wider than the window`;
      const far = furthestRight();
      // A phone keeps the width it zoomed out to while a popup placed again
      // in that wider window holds it, so what widened the page may lie
      // inside the window by now, and a pseudo-element, which has no box
      // of its own here, may reach past it. Then what it measures is named.
      if (far && far.reach > edge + WIDTH_SLACK_PX) add("page-overflow", far.el, `${wider}, by the box that reaches furthest right`, far.rect);
      else add("page-overflow", scope, `${wider}, with no box past the window now`);
    }
    for (const el of [scope, ...scope.querySelectorAll("*")]) {
      if (scrollsSideways(el) && shown(el)) add("sideways-scroll", el, `${el.scrollWidth - el.clientWidth}px wider than it shows`);
    }

    const runs: Run[] = [];
    const walker = document.createTreeWalker(scope, NodeFilter.SHOW_TEXT, {
      acceptNode: (node) => (node.textContent?.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT),
    });
    while (walker.nextNode()) {
      const node = walker.currentNode;
      const el = node.parentElement;
      if (!el || el.closest("script,style,noscript,template,svg")) continue;
      const range = document.createRange();
      range.selectNodeContents(node);
      const rects = [...range.getClientRects()].filter((r) => r.width > 0.5 && r.height > 0.5);
      const box = range.getBoundingClientRect();
      if (!rects.length || !shown(el, box)) continue;
      const frame = windowOf(el);
      const text = (node.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 60);
      const visible = rects.map((r) => cut(r, frame)).filter((r): r is Rect => r !== null);
      const whole = visible.length === rects.length && visible.every((r, i) => area(rects[i]) - area(r) < 1);
      runs.push({ el, text, rects, shown: visible, whole, box, onTop: false });
    }

    // Text under a dialog, a bar over the page or outside its scroll area is
    // covered, not overlapping. Text under a box without a fill still shows,
    // and so does a line that a chip covers only in part.
    for (const run of runs) {
      const r = run.shown[0];
      if (!r) continue;
      const middle = r.top + r.height / 2;
      run.onTop = PROBE_POINTS.some((share) => onTopAt(r.left + r.width * share, middle, run.el));
    }

    for (const run of runs) {
      const size = parseFloat(css(run.el).fontSize);
      // Cut off by a box that hides what overflows, each side judged by how
      // that box treats it: an ellipsis may shorten a line, a clamp may end
      // the text, a box that scrolls lets it be reached.
      let sideClip: Element | null = null;
      let endClip: Element | null = null;
      let sidesDone = false;
      let endsDone = false;
      let ellipsis = false;
      let clamp = false;
      for (let node: Element | null = run.el; node && node !== document.body && !(sidesDone && endsDone); node = node.parentElement) {
        const style = css(node);
        if (style.textOverflow === "ellipsis") ellipsis = true;
        if (style.webkitLineClamp && style.webkitLineClamp !== "none") clamp = true;
        if (!sidesDone && style.overflowX !== "visible") {
          sidesDone = true;
          if (hides(style.overflowX)) sideClip = node;
        }
        if (!endsDone && style.overflowY !== "visible") {
          endsDone = true;
          if (hides(style.overflowY)) endClip = node;
        }
      }
      if (run.onTop && (sideClip || endClip)) {
        const s = sideClip?.getBoundingClientRect();
        const e = endClip?.getBoundingClientRect();
        const lineSlack = EDGE_SLACK_PX + size * LINE_SLACK_SHARE;
        const outSides = !!s && run.rects.some((r) => r.left < s.left - EDGE_SLACK_PX || r.right > s.right + EDGE_SLACK_PX);
        const outEnds = !!e && run.rects.some((r) => r.top < e.top - lineSlack || r.bottom > e.bottom + lineSlack);
        if ((outSides && !ellipsis) || (outEnds && !clamp)) add("clipped-text", run.el, `"${run.text}"`, run.box);
        else if (outSides && run.el.closest(`${CONTROLS},[data-layout-whole]`)) add("truncated-control", run.el, `"${run.text}"`, run.box);
      }

      // Past the window's edge, unless a strip that scrolls sideways holds it.
      // A box that hides what overflows shows only the part inside it.
      const sides = sideClip?.getBoundingClientRect();
      const shownLeft = sides ? Math.max(run.box.left, sides.left) : run.box.left;
      const shownRight = sides ? Math.min(run.box.right, sides.right) : run.box.right;
      if (shownLeft < -1 || shownRight > width + 1) {
        let strip = false;
        for (let node: Element | null = run.el; node && node !== document.body; node = node.parentElement) {
          if (scrollsSideways(node)) strip = true;
        }
        if (!strip) add("offscreen-text", run.el, `"${run.text}"`, run.box);
      }

      if (options.phone && size / (options.textScale ?? 1) < TINY_TEXT_PX) {
        add("tiny-text", run.el, `${size}px "${run.text}"`, run.box);
        if (size < TINY_TEXT_FLOOR_PX) findings[findings.length - 1].allowed = null;
      }
    }

    // Sentences that wrap in a box too narrow or too wide to read well.
    const measuring = document.createElement("canvas").getContext("2d");
    const prose = new Set<Element>();
    for (const run of runs) {
      if (!getComputedStyle(run.el).fontFamily.includes(PROSE_FONT)) continue;
      let block: Element | null = run.el;
      while (block && getComputedStyle(block).display.startsWith("inline")) block = block.parentElement;
      if (block) prose.add(block);
    }
    for (const block of prose) {
      const style = getComputedStyle(block);
      const size = parseFloat(style.fontSize);
      const line = style.lineHeight === "normal" ? size * 1.2 : parseFloat(style.lineHeight);
      const range = document.createRange();
      range.selectNodeContents(block);
      if (!measuring || range.getBoundingClientRect().height < line * 1.5) continue;
      measuring.font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
      const ch = measuring.measureText("0".repeat(10)).width / 10;
      const room = block.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight);
      const scale = options.textScale ?? 1;
      // Too few a line is judged at the default text size, as a phone's large
      // text takes room on purpose. Too many is judged as drawn, so a box sized
      // in characters reads the same at any size.
      const drawn = room / ch;
      const measure = drawn * scale;
      const display = size / scale >= DISPLAY_PX;
      const tooFew = measure < MEASURE_MIN_CH && !display;
      if (tooFew || drawn > MEASURE_MAX_CH) {
        const text = (block.textContent ?? "").trim().replace(/\s+/g, " ").slice(0, 40);
        add("line-length", block, `room for ${Math.round(tooFew ? measure : drawn)} characters "${text}"`);
      }
    }

    // Text over text.
    const onTop = runs.filter((run) => run.onTop);
    for (let i = 0; i < onTop.length; i++) {
      for (let j = i + 1; j < onTop.length; j++) {
        const a = onTop[i];
        const b = onTop[j];
        if (a.el === b.el || a.el.contains(b.el) || b.el.contains(a.el)) continue;
        // A line that runs under a bar sticking to the edge of its scroll
        // area, as under the footer of a tall dialog, scrolls out from under it.
        const over = a.shown.find((ra) =>
          b.shown.some((rb) => {
            const both = cut(ra, rb);
            if (both === null || area(both) <= OVERLAP_SHARE * Math.min(area(ra), area(rb))) return false;
            const x = both.left + both.width / 2;
            const y = both.top + both.height / 2;
            const aTop = onTopAt(x, y, a.el);
            if (aTop && onTopAt(x, y, b.el)) return true;
            return !hiddenBySticky(x, y, aTop ? b.el : a.el);
          }),
        );
        if (over) add("text-overlap", a.el, `"${a.text}" over "${b.text}"`, over);
      }
    }

    /** The nearest box around `el` that is not inline. */
    function blockOf(el: Element) {
      for (let node: Element | null = el; node && node !== document.body; node = node.parentElement) {
        const display = css(node).display;
        if (display !== "inline" && display !== "contents") return node;
      }
      return el;
    }

    /** The typed object model keeps an auto margin as "auto", where computed styles give pixels. */
    function autoMargin(el: Element, side: "left" | "right") {
      const typed = (el as Element & { computedStyleMap?: () => { get(property: string): unknown } }).computedStyleMap?.();
      return !!typed && String(typed.get(`margin-${side}`)) === "auto";
    }

    /**
     * Which edge a block keeps, from how its layout places it: its text
     * alignment, auto margins, a grid cell's justification, a column of flex
     * items' alignment, or in a row of flex items the justification or a
     * growing item before it. A block that fills a wrapper keeps the edge the
     * wrapper keeps.
     */
    function anchorOf(block: Element, depth = 0): "left" | "right" | "center" {
      const style = css(block);
      if (style.textAlign === "right" || style.textAlign === "end") return "right";
      if (style.textAlign === "center") return "center";
      const parent = block.parentElement;
      if (!parent) return "left";
      const ps = css(parent);
      const left = autoMargin(block, "left");
      const right = autoMargin(block, "right");
      if (left && right) return "center";
      if (left) return "right";
      if (ps.display.includes("grid")) {
        const justify = /^(auto|normal)$/.test(style.justifySelf) ? ps.justifyItems : style.justifySelf;
        if (/(end|right)/.test(justify)) return "right";
        if (/center/.test(justify)) return "center";
      }
      if (ps.display.includes("flex") && ps.flexDirection.startsWith("column")) {
        const align = /^(auto|normal)$/.test(style.alignSelf) ? ps.alignItems : style.alignSelf;
        if (/(end|right)/.test(align)) return "right";
        if (/center/.test(align)) return "center";
      }
      if (ps.display.includes("flex") && !ps.flexDirection.startsWith("column")) {
        const items = [...parent.children].filter((item) => css(item).display !== "none" && css(item).position !== "absolute");
        const at = items.indexOf(block);
        if (/(flex-end|end|right)/.test(ps.justifyContent)) return "right";
        if (ps.justifyContent === "center") return "center";
        if (ps.justifyContent === "space-between" && items.length > 1 && at === items.length - 1) return "right";
        if (items.slice(0, at).some((item) => autoMargin(item, "left") || parseFloat(css(item).flexGrow) > 0)) return "right";
      }
      const inner = parent.clientWidth - parseFloat(ps.paddingLeft) - parseFloat(ps.paddingRight);
      const fills = Math.abs(block.getBoundingClientRect().width - inner) < 1;
      if (fills && depth < ANCHOR_DEPTH && parent !== document.body) return anchorOf(parent, depth + 1);
      return "left";
    }

    // Stacked text whose edges nearly line up, and items of a row whose
    // centers nearly meet, within one panel. A block is judged by all its text,
    // so "142" and "h" in two spans end where the "h" ends, and only blocks
    // that show whole are judged, as a line cut by its scroll area has its
    // middle moved.
    interface Leaf {
      block: Element;
      /** The first line, across every run of text in the block. */
      first: Rect;
      /** Where the last line ends, and the block's bottom. */
      lastRight: number;
      bottom: number;
      size: number;
      family: string;
      text: string;
      group: Element;
      anchor: "left" | "right" | "center";
    }
    const byBlock = new Map<Element, Run[]>();
    for (const run of onTop) {
      const block = blockOf(run.el);
      byBlock.set(block, [...(byBlock.get(block) ?? []), run]);
    }
    const leaves: Leaf[] = [];
    for (const [block, blockRuns] of byBlock) {
      if (blockRuns.some((run) => !run.whole)) continue;
      const rects = blockRuns.flatMap((run) => run.shown);
      const top = Math.min(...rects.map((r) => r.top));
      const bottom = Math.max(...rects.map((r) => r.bottom));
      const firstLine = rects.filter((r) => r.top - top < LINE_PX);
      const lastLine = rects.filter((r) => bottom - r.bottom < LINE_PX);
      const first = {
        left: Math.min(...firstLine.map((r) => r.left)),
        right: Math.max(...firstLine.map((r) => r.right)),
        top,
        bottom: Math.max(...firstLine.map((r) => r.bottom)),
        width: 0,
        height: 0,
      };
      first.width = first.right - first.left;
      first.height = first.bottom - first.top;
      const style = css(blockRuns[0].el);
      leaves.push({
        block,
        first,
        lastRight: Math.max(...lastLine.map((r) => r.right)),
        bottom,
        size: parseFloat(style.fontSize),
        family: style.fontFamily,
        text: blockRuns.map((run) => run.text).join(" ").slice(0, 60),
        group: block.closest(GROUPS) ?? document.body,
        anchor: anchorOf(block),
      });
    }
    const groups = new Map<Element, number>();
    const reported = new Set<string>();
    for (let i = 0; i < leaves.length; i++) {
      for (let j = i + 1; j < leaves.length; j++) {
        const a = leaves[i];
        const b = leaves[j];
        if (a.group !== b.group) continue;
        const union = (right: number) => {
          const left = Math.min(a.first.left, b.first.left);
          const upper = Math.min(a.first.top, b.first.top);
          const lower = Math.max(a.bottom, b.bottom);
          return { left, top: upper, right, bottom: lower, width: right - left, height: lower - upper };
        };

        const stacked = a.bottom <= b.first.top + 1 || b.bottom <= a.first.top + 1;
        const gap = Math.max(a.first.top, b.first.top) - Math.min(a.bottom, b.bottom);
        if (stacked && gap < STACK_GAP_PX && a.anchor === b.anchor && a.anchor !== "center") {
          const edge = (leaf: Leaf) => (a.anchor === "right" ? leaf.lastRight : leaf.first.left);
          const off = Math.abs(edge(a) - edge(b));
          // One finding for each pair of edges in a group, whichever block comes first.
          if (!groups.has(a.group)) groups.set(a.group, groups.size);
          const edges = [edge(a), edge(b)].map(Math.round).sort((x, y) => x - y);
          const key = `${groups.get(a.group)}:${a.anchor}:${edges.join(":")}`;
          if (off > NEAR_MISS_MIN_PX && off <= NEAR_MISS_MAX_PX && !reported.has(key)) {
            reported.add(key);
            const detail = `${a.anchor} edges ${off.toFixed(1)}px apart: "${a.text}" / "${b.text}"`;
            add("near-miss", a.block, detail, union(Math.max(a.lastRight, b.lastRight, a.first.right, b.first.right)), b.block);
          }
        }

        const shared = Math.min(a.first.bottom, b.first.bottom) - Math.max(a.first.top, b.first.top);
        const sameRow = shared > Math.min(a.first.height, b.first.height) / 2;
        const apart = Math.max(a.first.left, b.first.left) - Math.min(a.first.right, b.first.right);
        const off = Math.abs((a.first.top + a.first.bottom) / 2 - (b.first.top + b.first.bottom) / 2);
        const sameType = a.size === b.size && a.family === b.family;
        if (sameRow && sameType && apart >= 0 && apart < ROW_GAP_PX && off > ROW_MIN_OFF_PX && off <= ROW_MAX_OFF_PX) {
          const detail = `centers ${off.toFixed(1)}px apart: "${a.text}" / "${b.text}"`;
          add("off-center", a.block, detail, union(Math.max(a.first.right, b.first.right)), b.block);
        }
      }
    }

    // A seal beside its sentence, measured on the ink, as the eye sees it.
    for (const line of scope.querySelectorAll("[data-seal-line]")) {
      const seal = line.querySelector("[data-seal]");
      const ring = seal?.querySelector("[data-seal-ring]");
      const words = line.lastElementChild;
      if (!seal || !ring || !words || !shown(seal)) continue;
      const first = document.createTreeWalker(words, NodeFilter.SHOW_TEXT, {
        acceptNode: (node) => (node.textContent?.trim() ? NodeFilter.FILTER_ACCEPT : NodeFilter.FILTER_REJECT),
      }).nextNode();
      const host = first?.parentElement;
      if (!first || !host) continue;
      const r = ring.getBoundingClientRect();
      const middle = (r.top + r.bottom) / 2;
      // An empty inline-block's bottom is the baseline of the line it sits in.
      const mark = document.createElement("span");
      mark.style.cssText = "display: inline-block; width: 0; height: 0; vertical-align: baseline";
      host.insertBefore(mark, first);
      const baseline = mark.getBoundingClientRect().bottom;
      mark.remove();
      const caps = ink(host, "H");
      const off = Math.abs(baseline - caps.ascent / 2 - middle);
      if (off > SEAL_OFF_MAX_PX) {
        add("off-center", seal, `seal ${off.toFixed(2)}px off the middle of the capitals of "${(first.textContent ?? "").trim().slice(0, 40)}"`);
      }
    }

    // The number of every seal, beside a sentence or not, on the middle of its ring.
    for (const seal of scope.querySelectorAll("[data-seal]")) {
      const ring = seal.querySelector("[data-seal-ring]");
      if (!ring || !shown(seal)) continue;
      const r = ring.getBoundingClientRect();
      const middle = (r.top + r.bottom) / 2;
      const number = seal.querySelector<SVGTextElement>("[data-seal-number]");
      const matrix = number?.getScreenCTM();
      if (!number || !matrix) continue;
      const at = new DOMPoint(number.x.baseVal[0]?.value ?? 0, number.y.baseVal[0]?.value ?? 0).matrixTransform(matrix);
      const figures = ink(number, number.textContent ?? "", Math.hypot(matrix.a, matrix.b));
      const numberOff = Math.abs(at.y - (figures.ascent - figures.descent) / 2 - middle);
      if (numberOff > SEAL_OFF_MAX_PX) {
        add("off-center", number, `number ${numberOff.toFixed(2)}px off the middle of its ring`);
      }
    }

    // Icons beside their label.
    for (const icon of scope.querySelectorAll("svg")) {
      if (!shown(icon) || icon.closest("[data-seal]")) continue;
      const r = icon.getBoundingClientRect();
      if (r.width < ICON_MIN_PX || r.width > ICON_MAX_PX || r.height > ICON_MAX_PX) continue;
      if (area(r) - area(cut(r, windowOf(icon)) ?? { ...r, width: 0, height: 0 }) >= 1) continue;
      const middle = (r.top + r.bottom) / 2;
      // An icon scrolled under a bar over the page sits beside nothing of its own, as covered text does.
      if (!onTopAt(r.left + r.width / 2, middle, icon)) continue;
      let label: { run: Run; rect: Rect; gap: number } | null = null;
      for (const run of onTop) {
        const rect = run.shown[0];
        if (!rect || !run.whole) continue;
        const gap = rect.left - r.right;
        if (gap < 0 || gap > ICON_GAP_PX || Math.abs((rect.top + rect.bottom) / 2 - middle) > ICON_ROW_PX) continue;
        if (!label || gap < label.gap) label = { run, rect, gap };
      }
      if (!label) continue;
      const off = Math.abs((label.rect.top + label.rect.bottom) / 2 - middle);
      if (off > ICON_MIN_OFF_PX && off <= ICON_MAX_OFF_PX) {
        add("off-center", icon, `icon ${off.toFixed(1)}px off the middle of "${label.run.text}"`, undefined, label.run.el);
      }
    }

    // A wide window holds no field or button as wide as a page.
    if (innerWidth >= EXPANDED_WIDTH_PX) {
      for (const el of scope.querySelectorAll(STRETCHABLE)) {
        const r = el.getBoundingClientRect();
        if (r.width > STRETCH_MAX_PX && shown(el)) {
          const name = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim().slice(0, 30);
          add("stretched-control", el, `${Math.round(r.width)}px wide "${name}"`);
        }
      }
    }

    // Touch targets on a phone, and controls there that show only on hover,
    // where a touch lands: a control's own box,
    // grown by a box its ::after lays over it unless the control clips it. An
    // input hidden behind a swatch is judged by its label. Hit tests here see
    // the boxes laid over controls, so a neighbor's box over this control's
    // own counts as well.
    if (options.phone) {
      everyBox.disabled = true;
      try {
        for (const el of scope.querySelectorAll(TARGETS)) {
          const label = holder(el);
          const name = (el.getAttribute("aria-label") ?? el.textContent ?? label?.textContent ?? "").trim().slice(0, 30);
          if (!shown(el) && !(label && shown(label))) {
            if (!label && hoverOnly(el)) add("hover-only", el, `"${name}" takes touches but shows only on hover`);
            continue;
          }
          if (shown(el) && showsNothing(el)) add("hover-only", el, `"${name}" shows its icon and text only on hover`);
          const r = touchBox(el);
          if (r.width + TARGET_SLACK_PX < TARGET_MIN_PX || r.height + TARGET_SLACK_PX < TARGET_MIN_PX) {
            add("small-target", el, `${Math.round(r.width)}x${Math.round(r.height)} "${name}"`);
          }
          const taker = shown(el) ? takenBy(el) : null;
          if (taker) {
            const theirs = (taker.getAttribute("aria-label") ?? taker.textContent ?? "").trim().slice(0, 30);
            add("small-target", el, `"${theirs}" takes touches on "${name}"`);
          }
        }
      } finally {
        everyBox.disabled = false;
      }
    }

    return { findings, texts: runs.length };
  }

  // While it measures, every element takes part in hit-testing, so text that
  // lets the pointer through still counts where it is drawn. Pseudo-elements
  // stay out, as a panel's inner line laid over its content would answer for
  // the panel, which holds all its text, and the box a control lays over its
  // neighbors to take a touch for the control.
  const everyBox = document.createElement("style");
  everyBox.textContent = "* { pointer-events: auto !important } *::before, *::after { pointer-events: none !important }";
  document.documentElement.append(everyBox);
  try {
    return measure();
  } finally {
    everyBox.remove();
  }
}
