// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useEffectEvent, type RefObject } from "react";

/**
 * Hides the card a chart shows on Escape, which the pointer that called it
 * up never has to leave for, and once the chart's `frame` changes size, as
 * after a resize or a new text size, where the place it was put at no
 * longer holds.
 */
export function useCardDismissal(frame: RefObject<HTMLElement | null>, shown: boolean, hide: () => void) {
  const onHide = useEffectEvent(hide);
  useEffect(() => {
    const element = frame.current;
    if (!shown || !element) return;
    const size = { width: element.offsetWidth, height: element.offsetHeight };
    const observer = new ResizeObserver(() => {
      // An observer reports once as it starts, with the size the card was placed for.
      if (element.offsetWidth !== size.width || element.offsetHeight !== size.height) onHide();
    });
    observer.observe(element);
    const onKey = (event: KeyboardEvent) => {
      if (event.key === "Escape") onHide();
    };
    document.addEventListener("keydown", onKey);
    return () => {
      observer.disconnect();
      document.removeEventListener("keydown", onKey);
    };
  }, [frame, shown]);
}
