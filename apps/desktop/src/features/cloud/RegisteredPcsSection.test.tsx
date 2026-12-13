// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor, within } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { CloudDevice } from "@/lib/types";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { RegisteredPcsSection } from "./RegisteredPcsSection";

function pc(id: string, name: string, thisDevice = false): CloudDevice {
  return {
    this_device: thisDevice,
    id,
    client_device_id: `client-${id}`,
    device_name: name,
    platform: "windows",
    app_version: "0.6.0",
    registered_at: "2026-10-01T10:00:00.000Z",
    last_seen_at: "2026-10-19T10:00:00.000Z",
  };
}

/** The section for an account with this PC and an old laptop. */
function renderSection(removeDevice: (id: string) => Promise<void>) {
  const cloud = {
    account: { server: "https://vaultime.example.com", username: "player", account_id: "account-1" },
    homeNetwork: null,
    listDevices: vi.fn(async () => [pc("this", "Desktop", true), pc("old", "Old laptop")]),
    removeDevice,
  } as unknown as CloudSessionContextValue;
  render(
    <CloudSessionContext.Provider value={cloud}>
      <RegisteredPcsSection onListError={vi.fn()} />
    </CloudSessionContext.Provider>,
  );
}

describe("the PCs signed in to the account", () => {
  it("removes other PCs only", async () => {
    // Every PC shows, but this one has no Remove.
    const removeDevice = vi.fn(async () => {});
    renderSection(removeDevice);

    expect(await screen.findByText("Desktop, this PC")).toBeDefined();
    expect(screen.getByText("Old laptop")).toBeDefined();
    const remove = screen.getAllByRole("button", { name: "Remove" });
    expect(remove).toHaveLength(1);
    fireEvent.click(remove[0]);
    await waitFor(() => expect(removeDevice).toHaveBeenCalledWith("old"));
    await waitFor(() => expect(screen.queryByText("Old laptop")).toBeNull());
  });

  it("says a failed removal there", async () => {
    renderSection(vi.fn(async () => Promise.reject(new Error("the server did not answer"))));
    fireEvent.click(await screen.findByRole("button", { name: "Remove" }));
    const section = screen.getByRole("heading", { level: 2, name: "Your devices" }).closest("section")!;
    expect(await within(section).findByText("The server did not answer")).toBeTruthy();
    expect(screen.getByText("Old laptop")).toBeTruthy();
  });
});
