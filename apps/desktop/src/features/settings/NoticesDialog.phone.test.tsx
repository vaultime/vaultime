// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { androidNotices } from "@/lib/tauri";
import { NoticesDialog } from "./NoticesDialog";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  PHONE: true,
  DEVICE: "device",
  ANY_DEVICE: "device",
}));

vi.mock("@/lib/tauri", async (original) => ({
  ...(await original<object>()),
  androidNotices: vi.fn(),
}));

describe("the third-party notices on a phone", () => {
  afterEach(() => {
    vi.unstubAllGlobals();
  });

  it("shows what the app's build wrote", async () => {
    vi.mocked(androidNotices).mockResolvedValue("androidx.activity:activity 1.13.0, Apache-2.0");
    const fetched = vi.fn();
    vi.stubGlobal("fetch", fetched);
    render(<NoticesDialog onClose={() => {}} />);
    expect(await screen.findByText("androidx.activity:activity 1.13.0, Apache-2.0")).toBeDefined();
    // The notices the pages carry lack the Android libraries.
    expect(fetched).not.toHaveBeenCalled();
  });
});
