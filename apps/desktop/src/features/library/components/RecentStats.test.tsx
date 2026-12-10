// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it } from "vitest";
import type { GameSummary } from "@/features/library/library-context";
import { HOUR_MS } from "@/lib/constants";
import type { RecentPlay, Session } from "@/lib/types";
import { RecentStats } from "./RecentStats";

const recent: RecentPlay = {
  played_ms: 3 * HOUR_MS,
  runtime_ms: 3 * HOUR_MS,
  active_ms: 2 * HOUR_MS,
  sessions_count: 1,
  days_count: 1,
  games: [],
  longest_session_id: "s1",
};
const session = { id: "s1", game_id: "g1", started_at_wall: "2026-11-25 20:10:00", counted_runtime_ms: 3 * HOUR_MS } as Session;
const summary = { game: { id: "g1", title: "Velvet Static" } } as GameSummary;

describe("RecentStats", () => {
  it("hides a hidden game's name", () => {
    const hidden = { game: { id: "g1", title: "Velvet Static", is_hidden: true } } as GameSummary;
    render(<RecentStats recent={recent} summaries={[hidden]} sessions={[session]} />);
    expect(screen.getByText(/^A hidden game, \w+/)).toBeTruthy();
    expect(screen.queryByText(/Velvet/)).toBeNull();
  });

  it("reads 100 % only for all", () => {
    // Active for all but 40 seconds of three hours.
    const busy = { ...recent, active_ms: 3 * HOUR_MS - 40_000 };
    const { container } = render(<RecentStats recent={busy} summaries={[summary]} sessions={[session]} />);
    expect(container.textContent).toContain("Active share99%");
  });

  it("names the longest game first", () => {
    render(<RecentStats recent={recent} summaries={[summary]} sessions={[session]} />);
    expect(screen.getByText(/^Velvet Static, \w+/)).toBeTruthy();
  });
});
