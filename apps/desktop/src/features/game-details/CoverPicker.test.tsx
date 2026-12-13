// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import type { GameAssetView } from "@/lib/types";
import { afterEach, describe, expect, it, vi } from "vitest";
import { PLAYER_ARTWORK_SOURCE } from "@/lib/constants";
import * as api from "@/lib/tauri";
import { CoverPicker } from "./CoverPicker";

const platform = vi.hoisted(() => ({
  CAN: { saveFiles: true },
  DEVICE: "device",
  PHONE: true,
  openPicture: vi.fn(),
}));
vi.mock("@/lib/platform", () => platform);
vi.mock("@/lib/tauri", () => ({ openArtworkFile: vi.fn(), importGameAsset: vi.fn(), deleteGameAsset: vi.fn(async () => []) }));

const mocked = vi.mocked(api);

function renderPicker() {
  render(<CoverPicker gameId="game-1" gameTitle="Drift" assets={[]} onChanged={() => {}} scannable={false} />);
}

describe("the cover picker", () => {
  afterEach(() => {
    vi.clearAllMocks();
    platform.CAN.saveFiles = true;
  });

  it("lets go of an unreadable copy", async () => {
    const release = vi.fn(async () => {});
    platform.openPicture.mockResolvedValue({ path: "/cache/documents/1/broken.png", name: "broken.png", release });
    mocked.openArtworkFile.mockRejectedValue("failed to decode image");
    renderPicker();

    fireEvent.click(screen.getByRole("button", { name: "Add image" }));
    // The message names the phone's copy of the file, a path without spaces to wrap at.
    expect((await screen.findByRole("alert")).className).toContain("[overflow-wrap:anywhere]");
    // A picture, which a phone copies as the core reads one.
    expect(platform.openPicture).toHaveBeenCalledWith({ title: "Choose a cover image", typeName: "Images" });
    expect(mocked.openArtworkFile).toHaveBeenCalledWith("/cache/documents/1/broken.png");
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("says why a picture was refused", async () => {
    const refused = "This picture is too large. Pick one under 64 MB.";
    platform.openPicture.mockRejectedValue({ kind: "invalid", message: refused });
    renderPicker();

    fireEvent.click(screen.getByRole("button", { name: "Add image" }));
    expect((await screen.findByRole("alert")).textContent).toBe(`Could not open the image: ${refused}`);
    expect(mocked.openArtworkFile).not.toHaveBeenCalled();
    expect(screen.getByRole("button", { name: "Add image" })).toHaveProperty("disabled", false);
  });

  it("asks before deleting a cover", async () => {
    const cover = { id: "cover-1", source: PLAYER_ARTWORK_SOURCE, thumb_url: "art://thumb", is_preferred: true } as GameAssetView;
    const onChanged = vi.fn();
    render(<CoverPicker gameId="game-1" gameTitle="Drift" assets={[cover]} onChanged={onChanged} scannable={false} />);
    fireEvent.click(screen.getByRole("button", { name: "Delete your image 1" }));
    const ask = screen.getByRole("group", { name: "Delete this image?" });
    expect(ask.textContent).toContain("The next image becomes the cover.");
    // The safe answer has the focus.
    expect(document.activeElement).toBe(screen.getByRole("button", { name: "Keep it" }));
    fireEvent.click(screen.getByRole("button", { name: "Keep it" }));
    expect(screen.queryByRole("group", { name: "Delete this image?" })).toBeNull();
    expect(mocked.deleteGameAsset).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Delete your image 1" }));
    fireEvent.click(screen.getByRole("button", { name: "Delete" }));
    await waitFor(() => expect(mocked.deleteGameAsset).toHaveBeenCalledWith("game-1", "cover-1"));
    await waitFor(() => expect(screen.queryByRole("group", { name: "Delete this image?" })).toBeNull());
  });

  it("offers no image without files", () => {
    // The build opens no files, as the demo does.
    platform.CAN.saveFiles = false;
    renderPicker();
    expect(screen.queryByRole("button", { name: "Add image" })).toBeNull();
    expect(screen.getByText("No artwork yet.")).toBeTruthy();
  });
});
