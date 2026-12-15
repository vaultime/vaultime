// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { fireEvent, render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import { MINUTE_MS, SECOND_MS, USAGE_JOIN_GAP_MS } from "@/lib/constants";
import { formatClockTime } from "@/lib/time";
import type { Device, OwnCopy } from "@/lib/types";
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

/**
 * The line of `shown` on the device `thisDeviceId`, with the copies of its
 * play that fold into it and the one of this device the core says it corrects.
 */
function line(
  shown: ReturnType<typeof session>,
  thisDeviceId: string,
  copies: ReturnType<typeof session>[] = [],
  ownCopy?: OwnCopy,
) {
  const value = {
    devices: [PIXEL],
    thisDeviceId,
    links: [],
    unchecked: new Set<string>(),
  } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  render(
    <LibraryContext.Provider value={value}>
      <SessionLine
        session={shown}
        events={[]}
        gameTitle="Hades"
        copies={copies}
        ownCopy={ownCopy}
        onCorrected={() => {}}
      />
    </LibraryContext.Provider>,
  );
}

describe("a copy that counts nothing", () => {
  it("folds into the line that counts", () => {
    const counting = session(at(2026, 11, 30, 18, 0), 50, { device_id: "desktop" });
    line(counting, "desktop", [session(at(2026, 11, 30, 18, 0), 30, { device_id: "pixel" })]);
    expect(screen.getByText("Also read on Pixel 9, counted once.")).toBeTruthy();
  });

  it("corrects the copy of this device", () => {
    const counting = session(at(2026, 11, 30, 18, 0), 50, { device_id: "pixel" });
    const own = session(at(2026, 11, 30, 18, 1), 49, { id: "own", device_id: "phone" });
    line(counting, "phone", [own], { session_id: "own", counts_first: true });
    fireEvent.click(screen.getByRole("button", { name: "Correct the time" }));
    expect(screen.getByText(/It corrects the copy this PC read, from 18:01, which then counts first\./)).toBeTruthy();
  });

  it("corrects no unnamed copy", () => {
    // Its span looks close to the line's, but the core found it short.
    const counting = session(at(2026, 11, 30, 18, 0), 50, { device_id: "pixel" });
    line(counting, "phone", [session(at(2026, 11, 30, 18, 1), 49, { id: "own", device_id: "phone" })]);
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });

  it("promises the rank the core gives", () => {
    const counting = session(at(2026, 11, 30, 18, 0), 50, { device_id: "pixel" });
    // Its label as stored reads well, yet it would not count first.
    const own = session(at(2026, 11, 30, 18, 0), 50, { id: "own", device_id: "phone" });
    line(counting, "phone", [own], { session_id: "own", counts_first: false });
    fireEvent.click(screen.getByRole("button", { name: "Correct the time" }));
    expect(screen.getByText(/It corrects the copy this PC read, from 18:00\. A correction/)).toBeTruthy();
  });

  it("corrects nothing of another device", () => {
    const counting = session(at(2026, 11, 30, 18, 0), 50, { device_id: "pixel" });
    line(counting, "phone", [session(at(2026, 11, 30, 18, 5), 30, { device_id: "pixel" })]);
    expect(screen.queryByRole("button", { name: "Correct the time" })).toBeNull();
  });
});

describe("a line's time", () => {
  it("notes where the rest counts", () => {
    // The line leads with the time it counts.
    // 85 minutes on record: 20 counted with the copy the Pixel read, 10
    // set aside beside other play.
    const shown = session(at(2026, 11, 30, 18, 0), 85, {
      device_id: "desktop",
      copy_overlap_ms: 20 * MINUTE_MS,
      copy_overlap_active_ms: 20 * MINUTE_MS,
      copy_overlap_device: "pixel",
      set_aside_ms: 10 * MINUTE_MS,
      set_aside_active_ms: 10 * MINUTE_MS,
    });
    line(shown, "desktop");
    expect(screen.getByText(/^55m, all of it active\./)).toBeTruthy();
    expect(screen.getByText("20m counted with the copy read on Pixel 9.")).toBeTruthy();
    expect(screen.getByText("10m set aside for other play at the same time.")).toBeTruthy();
  });

  it("names no device for many", () => {
    // More than one device holds the time counted with another copy.
    const shown = session(at(2026, 11, 30, 18, 0), 30, { copy_overlap_ms: 30 * MINUTE_MS, counts_as_play: true });
    line(shown, "desktop");
    expect(screen.getByText("30m counted with another copy.")).toBeTruthy();
  });

  it("notes a part under a minute", () => {
    // A launcher open for 50 s beside a game, all of it set aside.
    const shown = session(at(2026, 11, 30, 18, 0), 1, {
      record_runtime_ms: 50 * SECOND_MS,
      record_active_ms: 50 * SECOND_MS,
      set_aside_ms: 50 * SECOND_MS,
      set_aside_active_ms: 50 * SECOND_MS,
    });
    line(shown, "desktop");
    expect(screen.getByText(/^No play counted for/)).toBeTruthy();
    expect(screen.getByText("Under a minute set aside for other play at the same time.")).toBeTruthy();
  });
});

describe("a held phone session", () => {
  // Shown up to its last checkpoint, as the core hands it over.
  const held = session(at(2026, 11, 30, 18, 0), 25, { device_id: "pixel", held_on: "Pixel 9" });
  const until = formatClockTime(new Date(held.ended_at_wall!));

  it("promises the end elsewhere", () => {
    line(held, "desktop");
    expect(screen.getByText(`Played on Pixel 9 up to ${until}. The phone adds the end with its next sync or backup after 10 minutes without the game.`)).toBeTruthy();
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
  });

  it("corrects it by a copy", () => {
    // On the phone that recorded it, which never adds to it again.
    line({ ...held, held_on: undefined, left_open_on: "Pixel 9", left_by_a_restore: true }, "pixel");
    fireEvent.click(screen.getByRole("button", { name: "Correct the time" }));
    expect(screen.getByText(/It stays open as it is, so the correction goes into a copy of its play/)).toBeTruthy();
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
