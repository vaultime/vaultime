// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/** A rule of the layout probe. */
export type Rule =
  | "page-overflow"
  | "sideways-scroll"
  | "offscreen-text"
  | "clipped-text"
  | "truncated-control"
  | "text-overlap"
  | "small-target"
  | "tiny-text"
  | "bad-allow";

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
}

export interface ProbeResult {
  findings: Finding[];
  /** How many runs of text it measured. */
  texts: number;
}

/**
 * Measures the page as the window shows it now. It runs inside the page and
 * is sent there as source, so it imports nothing and keeps every helper and
 * value inside.
 */
export function probe(options: ProbeOptions): ProbeResult {
  // How far text may poke out of a box that clips it, for rounding.
  const EDGE_SLACK_PX = 1.5;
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
  const TINY_TEXT_PX = 11;
  const ALLOW = "data-layout-allow";
  const RULES: Rule[] = [
    "page-overflow",
    "sideways-scroll",
    "offscreen-text",
    "clipped-text",
    "truncated-control",
    "text-overlap",
    "small-target",
    "tiny-text",
  ];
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

  function measure(): ProbeResult {
    // An exception names known rules and says why.
    for (const el of document.querySelectorAll(`[${ALLOW}]`)) {
      const value = el.getAttribute(ALLOW) ?? "";
      const allow = parseAllow(value);
      if (!allow || allow.rules.some((rule) => !RULES.includes(rule as Rule))) {
        add("bad-allow", el, `"${value}" needs known rules, then -- and the reason`);
      }
    }

    // The page itself never scrolls sideways, and a box inside it only when
    // it is a strip meant to.
    const root = document.scrollingElement ?? document.documentElement;
    if (root.scrollWidth > root.clientWidth + 1) add("page-overflow", document.body, `${root.scrollWidth - root.clientWidth}px wider than the window`);
    for (const el of document.body.querySelectorAll("*")) {
      if (scrollsSideways(el) && shown(el)) add("sideways-scroll", el, `${el.scrollWidth - el.clientWidth}px wider than it shows`);
    }

    const runs: Run[] = [];
    const walker = document.createTreeWalker(document.body, NodeFilter.SHOW_TEXT, {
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
      runs.push({ el, text, rects, shown: visible, box, onTop: false });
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
        else if (outSides && run.el.closest(CONTROLS)) add("truncated-control", run.el, `"${run.text}"`, run.box);
      }

      // Past the window's edge, unless a strip that scrolls sideways holds it.
      if (run.box.left < -1 || run.box.right > width + 1) {
        let strip = false;
        for (let node: Element | null = run.el; node && node !== document.body; node = node.parentElement) {
          if (scrollsSideways(node)) strip = true;
        }
        if (!strip) add("offscreen-text", run.el, `"${run.text}"`, run.box);
      }

      if (options.phone && size < TINY_TEXT_PX) add("tiny-text", run.el, `${size}px "${run.text}"`, run.box);
    }

    // Text over text.
    const onTop = runs.filter((run) => run.onTop);
    for (let i = 0; i < onTop.length; i++) {
      for (let j = i + 1; j < onTop.length; j++) {
        const a = onTop[i];
        const b = onTop[j];
        if (a.el === b.el || a.el.contains(b.el) || b.el.contains(a.el)) continue;
        const over = a.shown.find((ra) =>
          b.shown.some((rb) => {
            const both = cut(ra, rb);
            return both !== null && area(both) > OVERLAP_SHARE * Math.min(area(ra), area(rb));
          }),
        );
        if (over) add("text-overlap", a.el, `"${a.text}" over "${b.text}"`, over);
      }
    }

    // Touch targets on a phone.
    if (options.phone) {
      for (const el of document.querySelectorAll(TARGETS)) {
        if (!shown(el)) continue;
        const r = el.getBoundingClientRect();
        if (r.width < TARGET_MIN_PX || r.height < TARGET_MIN_PX) {
          const label = (el.getAttribute("aria-label") ?? el.textContent ?? "").trim().slice(0, 30);
          add("small-target", el, `${Math.round(r.width)}x${Math.round(r.height)} "${label}"`);
        }
      }
    }

    return { findings, texts: runs.length };
  }

  // While it measures, every element takes part in hit-testing, so text that
  // lets the pointer through still counts where it is drawn. Pseudo-elements
  // stay out, as a panel's inner line laid over its content would answer for
  // the panel, which holds all its text.
  const everyBox = document.createElement("style");
  everyBox.textContent = "* { pointer-events: auto !important }";
  document.documentElement.append(everyBox);
  try {
    return measure();
  } finally {
    everyBox.remove();
  }
}
