// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { screen } from "@testing-library/react";
import { beforeAll, describe, expect, it, vi } from "vitest";
import type { CAN as Can } from "@/lib/platform";
import { loadSampleData, openApp } from "@/test/app";
import { settle } from "@/test/waits";

// A phone build, whose core has no tray, login item, window size or pairing host.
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

/** Commands only a desktop's core registers, as `lib.rs` has them. */
const DESKTOP_ONLY = [
  "get_window_size",
  "login_item",
  "open_log_folder",
  "open_login_items",
  "open_privacy_settings",
  "pairing_answer",
  "pairing_close",
  "pairing_open",
  "pairing_status",
  "set_window_size",
  "tray_status",
];

type Invoke = (cmd: string, args?: Record<string, unknown>) => Promise<unknown>;
const calls: string[] = [];

beforeAll(async () => {
  await loadSampleData("?android=1");
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: Invoke } }).__TAURI_INTERNALS__;
  const answer = internals.invoke;
  internals.invoke = (cmd, args) => {
    calls.push(cmd);
    return answer(cmd, args);
  };
});

describe("the settings page on a phone", () => {
  it("asks only what a phone answers", { timeout: 20_000 }, async () => {
    openApp("/settings");
    await screen.findByRole("heading", { level: 1, name: "Settings" }, { timeout: 8000 });
    await settle();
    expect(calls.filter((cmd) => DESKTOP_ONLY.includes(cmd))).toEqual([]);
  });
});
