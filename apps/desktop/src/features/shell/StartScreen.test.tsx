// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { StartGate, StartScreen } from "./StartScreen";

vi.mock("@/lib/tauri", () => ({ startFromBackup: vi.fn() }));

const startFromBackup = vi.mocked(api.startFromBackup);

describe("the start screen of a phone", () => {
  afterEach(() => {
    vi.clearAllMocks();
  });

  it("restores only once asked and says what came of it", async () => {
    const onDone = vi.fn();
    startFromBackup.mockResolvedValue({ kind: "restored", note: "Started from the backup of Monday." });
    render(<StartScreen notice={{ kind: "asks", question: "It is not a database." }} onDone={onDone} />);
    expect(screen.getByRole("heading", { name: "The database did not open" })).toBeTruthy();
    expect(screen.getByText("It is not a database.")).toBeTruthy();
    expect(startFromBackup).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Restore the backup" }));
    await vi.waitFor(() => expect(onDone).toHaveBeenCalledWith({ kind: "restored", note: "Started from the backup of Monday." }));
    expect(startFromBackup).toHaveBeenCalledTimes(1);
  });

  it("shows a failed restore and stays", async () => {
    const onDone = vi.fn();
    startFromBackup.mockRejectedValue(new Error("the backup is damaged too"));
    render(<StartScreen notice={{ kind: "asks", question: "It is not a database." }} onDone={onDone} />);
    fireEvent.click(screen.getByRole("button", { name: "Restore the backup" }));
    const alert = await screen.findByRole("alert");
    expect(alert.textContent).toBe("The backup is damaged too");
    // A message may name a path, which has no spaces to wrap at.
    expect(alert.className).toContain("[overflow-wrap:anywhere]");
    expect(onDone).not.toHaveBeenCalled();
  });

  it("goes on to the library after a start from a backup", () => {
    const onDone = vi.fn();
    render(<StartScreen notice={{ kind: "restored", note: "Started from the backup of Monday." }} onDone={onDone} />);
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(onDone).toHaveBeenCalledWith(null);
  });

  it("lets the library show once nothing is left to say", () => {
    const library = <p>Library</p>;
    const { rerender } = render(<StartGate notice={null}>{library}</StartGate>);
    expect(screen.getByText("Library")).toBeTruthy();

    rerender(<StartGate key="told" notice={{ kind: "restored", note: "Started from the backup of Monday." }}>{library}</StartGate>);
    expect(screen.queryByText("Library")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Continue" }));
    expect(screen.getByText("Library")).toBeTruthy();
  });

  it("offers nothing when Vaultime cannot start", () => {
    render(<StartScreen notice={{ kind: "stopped", message: "Install the newest Vaultime." }} onDone={vi.fn()} />);
    expect(screen.getByRole("heading", { name: "Vaultime cannot start" })).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
