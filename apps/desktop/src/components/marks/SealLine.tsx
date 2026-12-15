// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useLayoutEffect, useRef, useState, type CSSProperties, type ElementType, type ReactNode } from "react";
import { cn } from "@/lib/utils";

/**
 * The height of Newsreader's capitals, in parts of the font size, as an
 * engine that draws them unsnapped shows them. It holds until the engine
 * measured the capitals it draws, see `capHeightOf`.
 */
const PROSE_CAP_HEIGHT_EM = 0.706;

/** The height of the capitals each font is drawn with, in pixels, by its CSS font. */
const capHeights = new Map<string, number>();
let measuring: CanvasRenderingContext2D | null | undefined;

/**
 * The height the engine draws the capitals of `style`'s font with, in
 * pixels, or null while the font is not in yet. Some engines snap glyphs to
 * whole pixels, so a ratio of the font size can miss them by most of a pixel.
 */
function capHeightOf(style: CSSStyleDeclaration): number | null {
  const font = `${style.fontStyle} ${style.fontWeight} ${style.fontSize} ${style.fontFamily}`;
  const known = capHeights.get(font);
  if (known !== undefined) return known;
  if (!document.fonts?.check?.(font)) return null;
  measuring ??= document.createElement("canvas").getContext("2d");
  if (!measuring) return null;
  measuring.font = font;
  const height = measuring.measureText("H").actualBoundingBoxAscent;
  capHeights.set(font, height);
  return height;
}

/**
 * A seal beside a sentence, its middle on the middle of the capitals of the
 * sentence's first line, so it stays there when the sentence wraps and as
 * the text grows. The seal hangs from the first line's baseline in a column
 * of its own: a box of no height on that baseline holds it, so the seal
 * never makes the line taller.
 */
export function SealLine({
  as: Tag = "p",
  seal,
  sealPx,
  className,
  style,
  children,
}: {
  as?: ElementType;
  seal: ReactNode;
  /** The seal's size, which its column takes. */
  sealPx: number;
  /** Sets the sentence's font, which the seal's column shares to find the same baseline. */
  className?: string;
  style?: CSSProperties;
  children: ReactNode;
}) {
  const words = useRef<HTMLSpanElement>(null);
  const [capPx, setCapPx] = useState<number | null>(null);

  useLayoutEffect(() => {
    const element = words.current;
    if (!element) return;
    let gone = false;
    const measure = () => {
      if (!gone) setCapPx(capHeightOf(getComputedStyle(element)));
    };
    measure();
    // The font may come in later, and the words grow with the text size.
    void document.fonts?.ready.then(measure);
    const observer = new ResizeObserver(measure);
    observer.observe(element);
    return () => {
      gone = true;
      observer.disconnect();
    };
  }, []);

  const capHalf = capPx === null ? `${PROSE_CAP_HEIGHT_EM / 2}em` : `${capPx / 2}px`;
  return (
    <Tag data-seal-line className={cn("flex items-start", className)} style={style}>
      <span aria-hidden="true" className="shrink-0" style={{ width: sealPx }}>
        {/* The baseline of the first line, which the seal hangs from. */}
        <span className="relative inline-block h-0 w-0 align-baseline">
          <span className="absolute left-0" style={{ top: `calc(-${capHalf} - ${sealPx / 2}px)` }}>
            {seal}
          </span>
        </span>
      </span>
      <span ref={words} className="min-w-0">
        {children}
      </span>
    </Tag>
  );
}
