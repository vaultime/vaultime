// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useMemo, useRef } from "react";

/**
 * Which part of a chart the pointer moved onto, for the parts' `onMouseMove`.
 * A page that scrolls brings part after part under a pointer at rest, which
 * enters each of them but never moves, so no card opens and no chart draws
 * again on the way. `onto` is true once for each part the pointer comes to,
 * and `off` forgets the part as the pointer leaves the chart.
 */
export function usePointedAt() {
  const at = useRef<string | number | null>(null);
  return useMemo(
    () => ({
      onto: (part: string | number) => {
        if (at.current === part) return false;
        at.current = part;
        return true;
      },
      off: () => {
        at.current = null;
      },
    }),
    [],
  );
}
