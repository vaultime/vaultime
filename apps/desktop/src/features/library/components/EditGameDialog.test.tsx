// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { EditGameDialog } from "./EditGameDialog";

const platform = vi.hoisted(() => ({ CAN: { useFiles: false }, openFileDialog: vi.fn(async () => "D:/Games/Tunic") }));
vi.mock("@/lib/platform", async (original) => ({ ...(await original<object>()), ...platform }));
vi.mock("@/lib/tauri", () => ({ updateGame: vi.fn(async () => {}), scanGameAssets: vi.fn(async () => []) }));

const phoneGame = { id: "drift", title: "Drift", executable_path: null, install_folder: null };
const pcGame = { id: "tunic", title: "Tunic", executable_path: "C:/Games/Tunic/Tunic.exe", install_folder: "C:/Games/Tunic" };

describe("editing a game", () => {
  afterEach(() => {
    vi.clearAllMocks();
    platform.CAN.useFiles = false;
  });

  it("asks phones for title only", async () => {
    // Games on a phone are apps without a program or folder.
    const onSaved = vi.fn();
    render(<EditGameDialog game={phoneGame} onClose={() => {}} onSaved={onSaved} />);
    expect(screen.queryByLabelText("Program")).toBeNull();
    expect(screen.queryByLabelText("Install folder")).toBeNull();
    expect(screen.queryByText(/scanned for cover art/)).toBeNull();
    expect(screen.getByText("The name Vaultime shows for this game.")).toBeTruthy();

    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Drift Legends" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.updateGame).toHaveBeenCalledWith("drift", { title: "Drift Legends", executable_path: "", install_folder: "" });
    expect(api.scanGameAssets).not.toHaveBeenCalled();
  });

  it("keeps hidden program and folder", async () => {
    // The build picks no files, so the dialog shows neither.
    const onSaved = vi.fn();
    render(<EditGameDialog game={pcGame} onClose={() => {}} onSaved={onSaved} />);
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalled());
    expect(api.updateGame).toHaveBeenCalledWith("tunic", {
      title: "Tunic",
      executable_path: pcGame.executable_path,
      install_folder: pcGame.install_folder,
    });
  });

  it("desktop picks program and folder", () => {
    platform.CAN.useFiles = true;
    render(<EditGameDialog game={pcGame} onClose={() => {}} onSaved={() => {}} />);
    expect((screen.getByLabelText("Program") as HTMLInputElement).value).toBe(pcGame.executable_path);
    expect((screen.getByLabelText("Install folder") as HTMLInputElement).value).toBe(pcGame.install_folder);
    expect(screen.getByRole("button", { name: "Choose the program" })).toBeTruthy();
    expect(screen.getByText("A new program or folder is scanned for cover art again.")).toBeTruthy();
  });

  it("scans only a new folder", async () => {
    platform.CAN.useFiles = true;
    const onSaved = vi.fn();
    const { unmount } = render(<EditGameDialog game={pcGame} onClose={() => {}} onSaved={onSaved} />);
    fireEvent.change(screen.getByLabelText("Title"), { target: { value: "Tunic Deluxe" } });
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(onSaved).toHaveBeenCalledOnce());
    expect(api.scanGameAssets).not.toHaveBeenCalled();
    unmount();

    render(<EditGameDialog game={pcGame} onClose={() => {}} onSaved={onSaved} />);
    fireEvent.click(screen.getByRole("button", { name: "Choose the install folder" }));
    await waitFor(() => expect((screen.getByLabelText("Install folder") as HTMLInputElement).value).toBe("D:/Games/Tunic"));
    fireEvent.click(screen.getByRole("button", { name: "Save" }));
    await waitFor(() => expect(api.scanGameAssets).toHaveBeenCalledWith("tunic"));
  });
});
