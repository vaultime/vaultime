// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import type { CloudBackupRecord } from "@/lib/types";
import { RestoreBackupDialog } from "./BackupDialogs";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  PHONE: true,
  DEVICE: "device",
  ANY_DEVICE: "device",
}));

const BACKUP = {
  id: "backup-1",
  label: "Before the reinstall",
  uploaded_at: "2026-11-26T19:14:00.000Z",
  status: "complete",
  metadata_json: { games_count: 7, sessions_count: 38 },
} as unknown as CloudBackupRecord;

describe("restoring a cloud backup on a phone", () => {
  it("asks for no restart", () => {
    // A phone tracks nothing live, so a restore needs no restart.
    render(
      <RestoreBackupDialog
        open
        onOpenChange={() => {}}
        target={BACKUP}
        takesOver={false}
        ready
        takeOver={false}
        onTakeOverChange={() => {}}
        busy={false}
        error={null}
        onRestore={() => {}}
        onCancel={() => {}}
      />,
    );
    const dialog = screen.getByRole("dialog", { name: "Restore this backup?" });
    expect(dialog.textContent).toContain("The download is checked against its checksum first.");
    expect(dialog.textContent).toContain("on this device");
    expect(dialog.textContent).not.toContain("restart");
  });
});
