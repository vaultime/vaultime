// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { HOUR_MS } from "@/lib/constants";
import type { Game } from "@/lib/types";
import { StepsAsideRow } from "./TrackingRows";

vi.mock("@/lib/tauri", () => ({
  // Games ran beside it for all but a sliver of its time.
  getStepsAsideHint: vi.fn(async () => ({ beside_ms: HOUR_MS, share: 0.996 })),
}));

describe("StepsAsideRow", () => {
  it("reads 100 % only for all", async () => {
    const game = { id: "launcher" } as Game;
    render(<StepsAsideRow game={game} on={false} sessions={[]} error={null} onChange={() => {}} />);
    expect(await screen.findByText(/, 99 % of its time\./)).toBeTruthy();
  });
});
