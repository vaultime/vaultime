// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as api from "@/lib/tauri";
import { CoverPicker } from "./CoverPicker";

const platform = vi.hoisted(() => ({
  CAN: { saveFiles: true },
  DEVICE: "device",
  PHONE: true,
  openFile: vi.fn(),
}));
vi.mock("@/lib/platform", () => platform);
vi.mock("@/lib/tauri", () => ({ openArtworkFile: vi.fn(), importGameAsset: vi.fn() }));

const mocked = vi.mocked(api);

function renderPicker() {
  render(<CoverPicker gameId="game-1" gameTitle="Drift" assets={[]} onChanged={() => {}} scannable={false} />);
}

describe("the cover picker", () => {
  afterEach(() => {
    vi.clearAllMocks();
    platform.CAN.saveFiles = true;
  });

  it("lets a phone pick any image through Android's picker and lets go of a copy it cannot open", async () => {
    const release = vi.fn(async () => {});
    platform.openFile.mockResolvedValue({ path: "/cache/documents/1/photo.heic", name: "photo.heic", release });
    mocked.openArtworkFile.mockRejectedValue("failed to detect image format");
    renderPicker();

    fireEvent.click(screen.getByRole("button", { name: "Add image" }));
    expect(await screen.findByRole("alert")).toBeTruthy();
    expect(platform.openFile).toHaveBeenCalledWith({
      title: "Choose a cover image",
      filters: [{ name: "Images", extensions: ["image/*"] }],
    });
    expect(mocked.openArtworkFile).toHaveBeenCalledWith("/cache/documents/1/photo.heic");
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("offers no image where the build opens no files, as in the demo", () => {
    platform.CAN.saveFiles = false;
    renderPicker();
    expect(screen.queryByRole("button", { name: "Add image" })).toBeNull();
    expect(screen.getByText("No artwork yet.")).toBeTruthy();
  });
});
