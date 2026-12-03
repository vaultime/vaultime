// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, waitFor } from "@testing-library/react";

/**
 * Waits for a check on mocks or values the page does not draw. `waitFor`
 * checks again when the document changes, else every 50 ms, which such a
 * check always waits out.
 */
export const waitUntil = (check: () => void) => waitFor(check, { interval: 5 });

/**
 * Lets what is due run, the promises and the timers without a delay, a few
 * rounds over, so a test can see that nothing more happens.
 */
export async function settle() {
  await act(async () => {
    for (let round = 0; round < 5; round += 1) await new Promise((resolve) => setTimeout(resolve, 0));
  });
}
