// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { at, session } from "@/test/sessions";
import { countsAsPlay } from "./sessions";

describe("countsAsPlay", () => {
  it("counts time that adds to the totals", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30))).toBe(true);
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30, { counted_runtime_ms: 60_000 }))).toBe(true);
  });

  it("skips a copy that counts nothing", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30, { counted_runtime_ms: 0 }))).toBe(false);
    const open = { ended_at_wall: null, counted_runtime_ms: 0 };
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 30, open))).toBe(false);
  });

  it("counts an open session just started", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 0, { ended_at_wall: null }))).toBe(true);
  });

  it("skips time all taken out", () => {
    expect(countsAsPlay(session(at(2026, 10, 5, 18), 0))).toBe(false);
  });
});
