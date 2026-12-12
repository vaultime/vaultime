// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { CloudBackupSection } from "./CloudBackupSection";

const session = vi.hoisted(() => ({
  enabled: true,
  account: null as { username: string } | null,
  oldAccount: null,
  locked: false,
}));

vi.mock("@/features/cloud/cloud-context", () => ({ useCloudSession: () => session }));
vi.mock("@/features/settings/settings-context", async () => {
  const { fakeSettings } = await import("@/test/settings");
  return { useSettings: () => fakeSettings() };
});

function show() {
  render(
    <MemoryRouter>
      <CloudBackupSection onError={() => {}} />
    </MemoryRouter>,
  );
  return screen.getByRole("switch", { name: "Use cloud backup" });
}

describe("the cloud backup switch", () => {
  it("turns off while signed out", () => {
    Object.assign(session, { account: null, locked: false });
    expect(show().getAttribute("aria-disabled")).not.toBe("true");
    expect(screen.getByText(/Connect and sign in/)).toBeTruthy();
  });

  it("stays on while signed in", () => {
    Object.assign(session, { account: { username: "anna" }, locked: false });
    expect(show().getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText(/is signed in/)).toBeTruthy();
  });

  it("stays on while the store is locked", () => {
    // The sign-in it may hide still reaches the server once the store opens.
    Object.assign(session, { account: null, locked: true });
    expect(show().getAttribute("aria-disabled")).toBe("true");
    expect(screen.getByText(/Unlock it on the/).textContent).toContain("Cloud page");
  });
});
