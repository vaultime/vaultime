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

  it("lets a phone pick the types the core reads and lets go of a copy it cannot open", async () => {
    const release = vi.fn(async () => {});
    platform.openFile.mockResolvedValue({ path: "/cache/documents/1/broken.png", name: "broken.png", release });
    mocked.openArtworkFile.mockRejectedValue("failed to decode image");
    renderPicker();

    fireEvent.click(screen.getByRole("button", { name: "Add image" }));
    // The message names the phone's copy of the file, a path without spaces to wrap at.
    expect((await screen.findByRole("alert")).className).toContain("[overflow-wrap:anywhere]");
    expect(platform.openFile).toHaveBeenCalledWith({ title: "Choose a cover image", filters: [expect.anything()] });
    // Android's picker offers the MIME types these name, so a HEIC photo, which the core cannot read, is not offered.
    const [{ filters }] = platform.openFile.mock.calls[0] as [{ filters: { extensions: string[] }[] }];
    expect(filters[0].extensions).toEqual(expect.arrayContaining(["png", "jpg", "webp", "svg"]));
    expect(filters[0].extensions).not.toContain("heic");
    expect(filters[0].extensions).not.toContain("image/*");
    expect(mocked.openArtworkFile).toHaveBeenCalledWith("/cache/documents/1/broken.png");
    expect(release).toHaveBeenCalledTimes(1);
  });

  it("offers no image where the build opens no files, as in the demo", () => {
    platform.CAN.saveFiles = false;
    renderPicker();
    expect(screen.queryByRole("button", { name: "Add image" })).toBeNull();
    expect(screen.getByText("No artwork yet.")).toBeTruthy();
  });
});
