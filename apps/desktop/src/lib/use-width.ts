// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useLayoutEffect, useState, type RefObject } from "react";
import { DEFAULT_FONT_PX } from "./constants";

/**
 * The layout width of an element, kept current as it resizes. Read before
 * the first paint, so a layout picked by it never shows another one first,
 * and without transforms, so an opening zoom does not skew it.
 */
export function useWidth(ref: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    setWidth(element.offsetWidth);
    const observer = new ResizeObserver(() => setWidth(element.offsetWidth));
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}

/**
 * The width of an element as it would be at the default text size: its
 * layout width shrunk by as much as a phone's larger text grew its font. A
 * shape picked by it changes where the text no longer fits, and changes
 * again when the text size does, as the element's height follows its text.
 */
export function useTextWidth(ref: RefObject<HTMLElement | null>): number {
  const [width, setWidth] = useState(0);
  useLayoutEffect(() => {
    const element = ref.current;
    if (!element) return;
    const measure = () => {
      const font = parseFloat(getComputedStyle(element).fontSize) || DEFAULT_FONT_PX;
      setWidth((element.offsetWidth * DEFAULT_FONT_PX) / font);
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => observer.disconnect();
  }, [ref]);
  return width;
}
