// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { ANDROID_LAUNCHER } from "@/lib/constants";
import { launcherName } from "@/lib/links";
import { LauncherMark } from "./LauncherMark";

const BRAND_MARKS = ["steam", "epic", "gog", "battlenet", "ea", "ubisoft", "riot", "rockstar", "itch", "legacy", "heroic", "lutris"];

// Simple Icons dropped Xbox and Amazon at their owners' request, HoYoverse's
// terms forbid using its logos, and Wargaming and Big Fish were never there.
const WITHOUT_A_FREE_MARK = ["hoyoplay", "xbox", "amazon", "wargaming", "bigfish"];

/** Whether the launcher drew its filled brand mark rather than a line icon. */
function drawsBrandMark(launcher: string) {
  const { container, unmount } = render(<LauncherMark launcher={launcher} />);
  const filled = container.querySelector('svg[fill="currentColor"]') !== null;
  unmount();
  return filled;
}

describe("LauncherMark", () => {
  it("draws the brand mark of every launcher that has a free one", () => {
    for (const launcher of BRAND_MARKS) {
      expect(launcherName(launcher), launcher).not.toBeNull();
      expect(drawsBrandMark(launcher), launcher).toBe(true);
    }
  });

  it("draws the Android robot for the games of a phone", () => {
    expect(drawsBrandMark(ANDROID_LAUNCHER)).toBe(true);
  });

  it("shows a shop for the launchers without a free mark", () => {
    for (const launcher of WITHOUT_A_FREE_MARK) {
      expect(launcherName(launcher), launcher).not.toBeNull();
      expect(drawsBrandMark(launcher), launcher).toBe(false);
    }
  });
});
