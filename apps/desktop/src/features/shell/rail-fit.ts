// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// How many of the games played last the rail has room for.

import { useLayoutEffect, useRef, useState, type RefObject } from "react";

/**
 * How many of `count` rows, `row` pixels high and `gap` apart, fit whole in
 * `space` pixels under their header, `header` pixels high. None when not one
 * does, so the header goes too. Before a row was measured, all of them.
 */
export function rowsThatFit(space: number, header: number, row: number, gap: number, count: number): number {
  if (row <= 0) return count;
  return Math.max(0, Math.min(count, Math.floor((space - header + gap) / (row + gap))));
}

/**
 * How many of `count` rows fit whole in `area` below the rest of its
 * `content`, measured again as the window or the text size changes, and
 * whether the rest alone is taller than `area`. `block` holds their rule,
 * label and list while any show.
 */
export function useRowsThatFit(
  area: RefObject<HTMLElement | null>,
  content: RefObject<HTMLElement | null>,
  block: RefObject<HTMLElement | null>,
  count: number,
): { rows: number; overflows: boolean } {
  const [fitting, setFitting] = useState({ rows: count, overflows: false });
  // The last sizes seen, kept for when no row shows to measure.
  const sizes = useRef({ header: 0, row: 0, gap: 0 });
  useLayoutEffect(() => {
    const areaElement = area.current;
    const contentElement = content.current;
    if (!areaElement || !contentElement) return;
    // In fractions of a pixel, as whole ones under-count at a larger text size and cut the last row.
    const height = (element: Element) => element.getBoundingClientRect().height;
    const measure = () => {
      const shown = block.current;
      const list = shown?.querySelector("ul");
      const first = list?.firstElementChild;
      if (shown && list && first) {
        sizes.current = {
          header: height(shown) - height(list),
          row: height(first),
          gap: parseFloat(getComputedStyle(list).rowGap) || 0,
        };
      }
      // The room the rest leaves, whatever of the rows shows now.
      const space = height(areaElement) - (height(contentElement) - (shown ? height(shown) : 0));
      const { header, row, gap } = sizes.current;
      const rows = rowsThatFit(space, header, row, gap, count);
      setFitting((last) => (last.rows === rows && last.overflows === space < 0 ? last : { rows, overflows: space < 0 }));
    };
    measure();
    const observer = new ResizeObserver(measure);
    observer.observe(areaElement);
    observer.observe(contentElement);
    return () => observer.disconnect();
    // Measured again once the rows it asked for show, as they bring the sizes.
  }, [area, content, block, count, fitting.rows]);
  return { rows: Math.min(fitting.rows, count), overflows: fitting.overflows };
}
