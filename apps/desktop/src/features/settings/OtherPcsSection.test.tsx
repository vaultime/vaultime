// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ContextType } from "react";
import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "@/features/cloud/cloud-context";
import { LibraryContext } from "@/features/library/library-context";
import { OtherPcsSection } from "./OtherPcsSection";

const can = vi.hoisted(() => ({ useFiles: true }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), CAN: can }));

function renderSection() {
  const library = { devices: [], thisDeviceId: "this", sessions: [], refresh: vi.fn() } as unknown as ContextType<
    typeof LibraryContext
  >;
  const cloud = { enabled: false, session: null, backupKeyReady: false, waitingMerges: [] } as unknown as CloudSessionContextValue;
  render(
    <LibraryContext.Provider value={library}>
      <CloudSessionContext.Provider value={cloud}>
        <OtherPcsSection onError={vi.fn()} />
      </CloudSessionContext.Provider>
    </LibraryContext.Provider>,
  );
}

describe("the backups of other devices", () => {
  it("come from a folder the player picks on a desktop", () => {
    can.useFiles = true;
    renderSection();
    expect(screen.getByRole("button", { name: "Pick a backup" })).toBeDefined();
  });

  it("come from the cloud on a phone, which opens no folders", () => {
    can.useFiles = false;
    renderSection();
    expect(screen.queryByRole("button", { name: "Pick a backup" })).toBeNull();
    expect(screen.getByText(/come in from the cloud, once cloud backup is on/)).toBeDefined();
  });
});
