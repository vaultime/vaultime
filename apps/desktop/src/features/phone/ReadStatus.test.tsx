// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { ReadStatus, ReadStatusLine } from "./ReadStatus";
import { noteUsage } from "./usage-status";

vi.mock("@/lib/tauri", () => ({ openUsageAccess: vi.fn(async () => {}), pausesWhenUnused: vi.fn(async () => false) }));
vi.mock("@/features/settings/settings-context", async () => {
  const { fakeSettings } = await import("@/test/settings");
  return { useSettings: () => fakeSettings() };
});

const EVENING = new Date(2026, 10, 28, 20, 14).getTime();

describe("the read status", () => {
  afterEach(() => {
    vi.useRealTimers();
    act(() => noteUsage({ access: null, countedUntilMs: null }));
  });

  it("shows nothing before Vaultime asked about access", () => {
    const { container } = render(<ReadStatus />);
    expect(container.textContent).toBe("");
  });

  it("says up to when play is counted", () => {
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

  it("says up to when play is counted though the check of the access failed", () => {
    vi.useFakeTimers({ now: new Date(2026, 10, 28, 21, 0) });
    act(() => noteUsage({ access: null, countedUntilMs: EVENING }));
    render(<ReadStatus />);
    expect(screen.getByText(/is counted up to/).textContent).toContain("20:14");
    expect(screen.queryByRole("button", { name: "Allow usage access" })).toBeNull();
  });

  it("says when nothing was counted yet", () => {
    act(() => noteUsage({ access: true, countedUntilMs: null }));
    render(<ReadStatusLine />);
    expect(screen.getByText("Counting play")).toBeDefined();
  });

  it("asks for usage access while Vaultime has none, and opens Android's page for it", () => {
    act(() => noteUsage({ access: false, countedUntilMs: EVENING }));
    render(
      <>
        <ReadStatus />
        <ReadStatusLine />
      </>,
    );
    expect(screen.getByText("No usage access")).toBeDefined();
    fireEvent.click(screen.getByRole("button", { name: "Allow usage access" }));
    expect(api.openUsageAccess).toHaveBeenCalled();
  });
});
