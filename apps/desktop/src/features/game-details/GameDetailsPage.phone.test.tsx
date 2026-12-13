// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { loadSampleData, openApp } from "@/test/app";

// A phone build, which sees no game run.
vi.mock("@/lib/platform", async (original) => {
  const actual = await original<{ CAN: typeof Can }>();
  return {
    ...actual,
    PHONE: true,
    DEVICE: "device",
    ANY_DEVICE: "device",
    CAN: {
      ...actual.CAN,
      useFiles: false,
      watchPrograms: false,
      runInBackground: false,
      sizeWindow: false,
      updateItself: false,
      trackLive: false,
      readSteam: false,
    },
  };
});

beforeAll(async () => {
  // Games none of which was played yet, the last two among the phone's apps.
  await loadSampleData("?mock=unplayed");
  // The first came from another device, and the second has no program.
  const { games } = await import("@/dev/mock/library");
  Object.assign(games[0], { origin_device_id: "laptop" });
  Object.assign(games[1], { executable_path: null, install_folder: null, launcher_source: null });
});

/** The sentence under the title of a game's page. */
async function sentenceOf(gameId: string) {
  const page = openApp(`/library/${gameId}`);
  const sentence = await screen.findByText(/^Not played yet\./, undefined, { timeout: 8000 });
  const text = sentence.textContent;
  page.unmount();
  return text;
}

describe("the page of a game never played, on a phone", () => {
  it("says how own apps count", { timeout: 20_000 }, async () => {
    // Games of another device or without a program say nothing of the sort.
    const errors = vi.spyOn(console, "error");
    expect(await sentenceOf("game-6")).toBe(
      "Not played yet. Vaultime counts it from the usage history of this device once you play it.",
    );
    expect(await sentenceOf("game-1")).toBe("Not played yet.");
    expect(await sentenceOf("game-2")).toBe("Not played yet.");
    expect(errors).not.toHaveBeenCalled();
  });

  it("says next read brings sessions", { timeout: 20_000 }, async () => {
    openApp("/library/game-6");
    expect(
      await screen.findByText(/^No sessions yet\./, undefined, { timeout: 8000 }).then((line) => line.textContent),
    ).toBe("No sessions yet. They appear here when you come back to Vaultime after you play.");
  });
});
