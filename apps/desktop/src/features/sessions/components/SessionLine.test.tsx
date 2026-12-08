// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { MINUTE_MS, USAGE_JOIN_GAP_MS } from "@/lib/constants";
import { formatClockTime } from "@/lib/time";
import type { Device } from "@/lib/types";
import { at, session } from "@/test/sessions";
import { SessionLine } from "./SessionLine";

const PIXEL: Device = {
  id: "pixel",
  platform: "android",
  app_version: "0.8.0",
  key_id: null,
  registered_at: "2026-11-01T00:00:00Z",
  name: "Pixel 9",
  merged_at: "2026-11-30T20:00:00Z",
};

/** The line of `shown` on the device `thisDeviceId`. */
function line(shown: ReturnType<typeof session>, thisDeviceId: string) {
  const value = {
    devices: [PIXEL],
    thisDeviceId,
    links: [],
    unchecked: new Set<string>(),
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  render(
    <LibraryContext.Provider value={value}>
      <SessionLine session={shown} events={[]} gameTitle="Hades" onCorrected={() => {}} />
    </LibraryContext.Provider>,
  );
}

describe("a held phone session", () => {
  // Shown up to its last checkpoint, as the core hands it over.
  const held = session(at(2026, 11, 30, 18, 0), 25, { device_id: "pixel", held_on: "Pixel 9" });
  const until = formatClockTime(new Date(held.ended_at_wall!));

  it("promises the end elsewhere", () => {
    line(held, "desktop");
    expect(screen.getByText(`Played on Pixel 9 up to ${until}. The phone adds the end once Vaultime opens there.`)).toBeTruthy();
    expect(screen.queryByText(/Played on Pixel 9\.$/)).toBeNull();
    expect(screen.queryByText(/now/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });

  it("says when it ends", () => {
    line(held, "pixel");
    const gap = USAGE_JOIN_GAP_MS / MINUTE_MS;
    expect(
      screen.getByText(`Counted up to ${until}. Vaultime adds the end once ${gap} minutes pass without the game.`),
    ).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });

  it("says a restore left it open", () => {
    line({ ...held, held_on: undefined, left_open_on: "Pixel 9" }, "pixel");
    expect(
      screen.getByText(`Counted up to ${until}. A restore brought it back open, so later play counts as a session of its own.`),
    ).toBeTruthy();
    expect(screen.queryByText(/adds the end/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });

  it("says so on other devices", () => {
    line({ ...held, held_on: undefined, left_open_on: "Pixel 9", left_by_a_restore: true }, "desktop");
    expect(
      screen.getByText(
        `Played on Pixel 9 up to ${until}. A restore brought it back open there, so later play counts as a session of its own.`,
      ),
    ).toBeTruthy();
    expect(screen.queryByText(/adds the end/)).toBeNull();
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });

  it("reads plainly once ended", () => {
    line(session(at(2026, 11, 30, 18, 0), 40, { device_id: "pixel" }), "desktop");
    expect(screen.getByText(/Played on Pixel 9\./)).toBeTruthy();
    expect(screen.queryByText(/adds the end/)).toBeNull();
  });
});
