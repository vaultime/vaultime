// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { MINUTE_MS } from "@/lib/constants";
import * as api from "@/lib/tauri";
import type { Session } from "@/lib/types";
import { at, session } from "@/test/sessions";
import { CorrectSessionDialog } from "./CorrectSessionDialog";

vi.mock("@/lib/tauri", () => ({
  previewTrim: vi.fn(),
  trimSession: vi.fn(async () => {}),
  discardSession: vi.fn(async () => {}),
}));

// Two hours from 19:00, 100 minutes of them active.
const evening = session(at(2026, 11, 20, 19), 120, { id: "evening", record_active_ms: 100 * MINUTE_MS });
// Where the core says a new end may lie: the session's own start and end.
const bounds = { shown: [{ from: evening.started_at_wall, to: evening.ended_at_wall ?? "" }] };

function open(played: Session = evening) {
  const onOpenChange = vi.fn();
  const onCorrected = vi.fn();
  render(
    <CorrectSessionDialog
      session={played}
      gameTitle="Velvet Static"
      open
      onOpenChange={onOpenChange}
      onCorrected={onCorrected}
    />,
  );
  return { onOpenChange, onCorrected };
}

const correct = () => screen.getByRole("button", { name: "Correct" });
const why = (text: string) => fireEvent.change(screen.getByLabelText("Why"), { target: { value: text } });

describe("CorrectSessionDialog", () => {
  beforeEach(() => {
    // Kept up to its own end, a session keeps all of its time.
    vi.mocked(api.previewTrim)
      .mockReset()
      .mockResolvedValue({ runtime_ms: 120 * MINUTE_MS, active_ms: 100 * MINUTE_MS, idle_ms: 20 * MINUTE_MS, ...bounds });
    vi.mocked(api.trimSession).mockClear();
    vi.mocked(api.discardSession).mockClear();
  });

  it("changes nothing until a cut and a reason are given", () => {
    open();
    expect(screen.getByText("Nothing changes yet.")).toBeTruthy();
    why("Left it running");
    expect(correct()).toHaveProperty("disabled", true);
  });

  it("takes out all of a session's time with the reason", async () => {
    const { onOpenChange, onCorrected } = open();
    fireEvent.click(screen.getByLabelText(/Take out all its time/));
    expect(screen.getByText("Counts 0m instead of 2h 00m, 0m of it active.")).toBeTruthy();
    expect(correct()).toHaveProperty("disabled", true);
    why("Only the launcher was open");
    fireEvent.click(correct());

    await waitFor(() => expect(onCorrected).toHaveBeenCalled());
    expect(api.discardSession).toHaveBeenCalledWith("evening", "Only the launcher was open");
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("counts a session only up to a time, with what the core says it keeps", async () => {
    vi.mocked(api.previewTrim).mockResolvedValue({
      runtime_ms: 60 * MINUTE_MS,
      active_ms: 50 * MINUTE_MS,
      idle_ms: 10 * MINUTE_MS,
      ...bounds,
    });
    const { onCorrected } = open();
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T20:00" } });
    const cut = new Date(2026, 10, 20, 20).toISOString();

    expect(await screen.findByText("Counts 1h 00m instead of 2h 00m, 50m of it active.")).toBeTruthy();
    expect(api.previewTrim).toHaveBeenCalledWith("evening", cut);
    why("Fell asleep");
    fireEvent.click(correct());
    await waitFor(() => expect(onCorrected).toHaveBeenCalled());
    expect(api.trimSession).toHaveBeenCalledWith("evening", cut, "Fell asleep");
  });

  it("shows the record of a copy that counts less", () => {
    // An hour of it counts with another copy, which the record still holds.
    open({ ...evening, copy_overlap_ms: 60 * MINUTE_MS, counted_runtime_ms: 60 * MINUTE_MS });
    expect(screen.getByText("Recorded")).toBeTruthy();
    expect(screen.getByText(/^2h 00m, 1h 40m active$/)).toBeTruthy();
  });

  it("refuses a time outside the session", () => {
    open();
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T22:00" } });
    why("Fell asleep");
    expect(correct()).toHaveProperty("disabled", true);
    expect(api.previewTrim).not.toHaveBeenCalledWith("evening", new Date(2026, 10, 20, 22).toISOString());
  });

  it("offers time past its end", async () => {
    // The clock was set back half an hour before 21:00, so it showed up to 21:30.
    vi.mocked(api.previewTrim).mockResolvedValue({
      runtime_ms: 120 * MINUTE_MS,
      active_ms: 100 * MINUTE_MS,
      idle_ms: 20 * MINUTE_MS,
      shown: [{ from: evening.started_at_wall, to: new Date(2026, 10, 20, 21, 30).toISOString() }],
    });
    open();
    expect(await screen.findByText(/Any time from 19:00 to 21:30/)).toBeTruthy();
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T21:15" } });
    await waitFor(() =>
      expect(api.previewTrim).toHaveBeenCalledWith("evening", new Date(2026, 10, 20, 21, 15).toISOString()),
    );
  });

  it("drops stretches under a minute", async () => {
    // Its clock showed 19:00 to 20:00, then 20:30:30 to 20:30:50 after a step ahead.
    vi.mocked(api.previewTrim).mockResolvedValue({
      runtime_ms: 120 * MINUTE_MS,
      active_ms: 100 * MINUTE_MS,
      idle_ms: 20 * MINUTE_MS,
      shown: [
        { from: evening.started_at_wall, to: new Date(2026, 10, 20, 20).toISOString() },
        {
          from: new Date(2026, 10, 20, 20, 30, 30).toISOString(),
          to: new Date(2026, 10, 20, 20, 30, 50).toISOString(),
        },
      ],
    });
    open();
    expect(await screen.findByText("Any time from 19:00 to 20:00.")).toBeTruthy();
  });

  it("offers only stretches it showed", async () => {
    // Its clock showed 19:00:30 to 20:00 and 20:30 to 21:00, the half hour between skipped.
    vi.mocked(api.previewTrim).mockResolvedValue({
      runtime_ms: 120 * MINUTE_MS,
      active_ms: 100 * MINUTE_MS,
      idle_ms: 20 * MINUTE_MS,
      shown: [
        { from: new Date(2026, 10, 20, 19, 0, 30).toISOString(), to: new Date(2026, 10, 20, 20).toISOString() },
        { from: new Date(2026, 10, 20, 20, 30).toISOString(), to: evening.ended_at_wall ?? "" },
      ],
    });
    open();
    expect(await screen.findByText("Any time from 19:01 to 20:00 or from 20:30 to 21:00.")).toBeTruthy();
    expect(screen.getByLabelText("Stopped playing at").getAttribute("min")).toBe("2026-11-20T19:01");
    const between = new Date(2026, 10, 20, 20, 15).toISOString();
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T20:15" } });
    why("Fell asleep");
    expect(correct()).toHaveProperty("disabled", true);
    expect(api.previewTrim).not.toHaveBeenCalledWith("evening", between);
  });

  it("says when what a cut keeps cannot be worked out", async () => {
    vi.mocked(api.previewTrim).mockRejectedValue({ kind: "database", message: "Database is locked" });
    open();
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T20:00" } });
    expect(await screen.findByText(/What it would leave could not be worked out/)).toBeTruthy();
  });

  it("stays open with the reason when saving fails", async () => {
    vi.mocked(api.discardSession).mockRejectedValueOnce({ kind: "database", message: "Database is locked" });
    const { onOpenChange, onCorrected } = open();
    fireEvent.click(screen.getByLabelText(/Take out all its time/));
    why("Only the launcher was open");
    fireEvent.click(correct());

    expect(await screen.findByText(/Database is locked/)).toBeTruthy();
    expect(onCorrected).not.toHaveBeenCalled();
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
    expect(correct()).toHaveProperty("disabled", false);
  });

  it("names the label a correction leaves", () => {
    for (const [status, label] of [
      ["local", "it is labeled Edited."],
      ["suspicious", "it stays labeled Suspicious."],
      ["manual", "it stays labeled Manual."],
    ] as const) {
      const { unmount } = render(
        <CorrectSessionDialog
          session={{ ...evening, integrity_status: status }}
          open
          onOpenChange={() => {}}
          onCorrected={() => {}}
        />,
      );
      expect(screen.getByText(new RegExp(label))).toBeTruthy();
      unmount();
    }
  });

  it("words shared time against the record", async () => {
    // Its line reads 1h 20m, the 40 minutes another copy holds left out.
    const shared = { ...evening, copy_overlap_ms: 40 * MINUTE_MS, counted_runtime_ms: 80 * MINUTE_MS };
    vi.mocked(api.previewTrim).mockResolvedValue({
      runtime_ms: 60 * MINUTE_MS,
      active_ms: 50 * MINUTE_MS,
      idle_ms: 10 * MINUTE_MS,
      ...bounds,
    });
    open(shared);
    fireEvent.change(screen.getByLabelText("Stopped playing at"), { target: { value: "2026-11-20T20:00" } });
    expect(
      await screen.findByText("Keeps 1h 00m of its 2h 00m on record. Time another copy of its play holds counts there once."),
    ).toBeTruthy();
    expect(screen.queryByText(/instead of/)).toBeNull();
  });
});
