// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { ClockGuess } from "@/lib/types";
import { ClockGuessNotice } from "./ClockGuessNotice";
import { guessedDays, noteUsage } from "./usage-status";

const core = vi.hoisted(() => ({ hideClockGuess: vi.fn<(shown: ClockGuess) => Promise<ClockGuess | null>>(async () => null) }));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));

const Notice = ClockGuessNotice;

const day = (date: number) => new Date(2026, 11, date, 20, 0).getTime();
const guess = (...plays: [number, number][]): ClockGuess => ({
  plays: plays.map(([from_ms, until_ms]) => ({ from_ms, until_ms })),
});

describe("the line about play that may show twice", () => {
  beforeEach(() => vi.clearAllMocks());
  afterEach(() => act(() => noteUsage({ clockGuess: null })));

  it("shows nothing without such play", () => {
    render(<Notice />);
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("names the days and goes once hidden", async () => {
    act(() => noteUsage({ clockGuess: guess([day(3), day(5)]) }));
    render(<Notice />);
    expect(screen.getByText(/may show twice/).textContent).toBe(
      "This PC's clock may have been set while Vaultime could not follow it, so play from 3 to 5 December may show twice. Check those days in the journal.",
    );
    fireEvent.click(screen.getByRole("button", { name: "Hide the line about the clock" }));
    await waitFor(() => expect(screen.queryByText(/may show twice/)).toBeNull());
    expect(core.hideClockGuess).toHaveBeenCalledWith(guess([day(3), day(5)]));
  });

  it("keeps play named meanwhile", async () => {
    core.hideClockGuess.mockResolvedValueOnce(guess([day(3), day(7)]));
    act(() => noteUsage({ clockGuess: guess([day(3), day(5)]) }));
    render(<Notice />);
    fireEvent.click(screen.getByRole("button", { name: "Hide the line about the clock" }));
    await waitFor(() => expect(screen.getByText(/may show twice/).textContent).toContain("from 3 to 7 December"));
  });

  it("names one day once", () => {
    act(() => noteUsage({ clockGuess: guess([day(3), day(3) + 1]) }));
    render(<Notice />);
    expect(screen.getByText(/may show twice/).textContent).toContain("play on 3 December may show twice");
  });

  it("names days apart apart", () => {
    expect(guessedDays(guess([day(20), day(25)], [day(3), day(3) + 1]).plays)).toBe(
      "on 3 December and from 20 to 25 December",
    );
    expect(guessedDays(guess([day(3), day(4)], [day(4), day(5)], [day(9), day(9)]).plays)).toBe(
      "from 3 to 5 December and on 9 December",
    );
    expect(guessedDays(guess([day(3), day(3)], [day(4), day(4)]).plays)).toBe("from 3 to 4 December");
  });
});
