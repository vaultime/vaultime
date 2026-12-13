// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { ReadStatus, ReadStatusLine } from "./ReadStatus";
import { noteUsage } from "./usage-status";

vi.mock("@/lib/tauri", () => ({
  openUsageAccess: vi.fn(async () => {}),
  openAppInfo: vi.fn(async () => {}),
  pausesWhenUnused: vi.fn(async () => false),
}));
vi.mock("@/features/settings/settings-context", async () => {
  const { fakeSettings } = await import("@/test/settings");
  return { useSettings: () => fakeSettings() };
});

const EVENING = new Date(2026, 10, 28, 20, 14).getTime();

describe("the read status", () => {
  afterEach(() => {
    vi.useRealTimers();
    act(() => noteUsage({ access: null, countedUntilMs: null, clockGuess: null }));
  });

  it("shows nothing before access check", () => {
    const { container } = render(<ReadStatus />);
    expect(container.textContent).toBe("");
  });

  it("says how far play counts", () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 28, 21, 0) });
    act(() => noteUsage({ access: true, countedUntilMs: EVENING }));
    render(
      <>
        <ReadStatus />
        <ReadStatusLine />
      </>,
    );
    expect(screen.getByText(/is counted up to/).textContent).toContain("20:14");
    expect(screen.getByText(/^Counted up to/).textContent).toBe("Counted up to 20:14");
  });

  it("outlives a failed access check", () => {
    // The line still says up to when play is counted.
    vi.useFakeTimers({ now: new Date(2026, 10, 28, 21, 0) });
    act(() => noteUsage({ access: null, countedUntilMs: EVENING }));
    render(<ReadStatus />);
    expect(screen.getByText(/is counted up to/).textContent).toContain("20:14");
    expect(screen.queryByRole("button", { name: "Allow usage access" })).toBeNull();
  });

  it("names each Hide by its line", async () => {
    vi.mocked(api.pausesWhenUnused).mockResolvedValueOnce(true);
    const guess = { plays: [{ from_ms: EVENING - 60_000, until_ms: EVENING }] };
    act(() => noteUsage({ access: true, countedUntilMs: EVENING, clockGuess: guess }));
    render(<ReadStatus />);
    expect(await screen.findByRole("button", { name: "Hide the line about pausing" })).toBeDefined();
    expect(screen.getByRole("button", { name: "Hide the line about the clock" })).toBeDefined();
  });

  it("says when nothing was counted yet", () => {
    act(() => noteUsage({ access: true, countedUntilMs: null }));
    render(<ReadStatusLine />);
    expect(screen.getByText("Counting play")).toBeDefined();
  });

  it("asks for missing usage access", async () => {
    // Its button opens the page of Android that gives the access.
    act(() => noteUsage({ access: false, countedUntilMs: EVENING }));
    render(
      <>
        <ReadStatus />
        <ReadStatusLine />
      </>,
    );
    expect(screen.getByText("No usage access")).toBeDefined();
    expect(screen.queryByRole("button", { name: "Open App info" })).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Allow usage access" }));
    expect(api.openUsageAccess).toHaveBeenCalled();

    // Android 15 and later hold usage access back for an app installed from a file, as at the setup.
    expect(await screen.findByText(/Allow restricted settings/)).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Open App info" }));
    expect(api.openAppInfo).toHaveBeenCalledTimes(1);

    // Once Android gave it, the way to it goes.
    act(() => noteUsage({ access: true }));
    expect(screen.queryByText(/Allow restricted settings/)).toBeNull();
  });
});
