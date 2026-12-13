// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useState } from "react";
import { flushSync } from "react-dom";
import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { ClaimStatus, LinkPreview } from "@/lib/types";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { JoinByCodeSection } from "./JoinByCode";

const PREVIEW: LinkPreview = { server: "https://vaultime.example.com", username: "player" };

const core = vi.hoisted(() => ({
  cloudScanCode: vi.fn<(luma: string, width: number) => Promise<LinkPreview | null>>(),
  openAppSettings: vi.fn(async () => {}),
}));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/constants", async (original) => ({ ...(await original<object>()), LINK_POLL_MS: 1 }));

// A camera that shows one frame each time scanning starts, or none at all.
const camera = vi.hoisted(() => ({ state: "on", retry: vi.fn() }));
vi.mock("./scan", async (original) => {
  const { useEffect, useRef } = await import("react");
  return {
    ...(await original<object>()),
    useCameraFrames: (active: boolean, read: (luma: string, width: number) => Promise<boolean>) => {
      const video = useRef<HTMLVideoElement>(null);
      const shown = useRef(false);
      useEffect(() => {
        if (!active) shown.current = false;
        if (!active || shown.current || camera.state !== "on") return;
        shown.current = true;
        void read("AAAAAA==", 2);
      });
      return { video, camera: camera.state, retry: camera.retry };
    },
  };
});

function renderSection(claims: ClaimStatus[], homeNetwork: string | null = null) {
  const cloud = {
    homeNetwork,
    joinLink: vi.fn(async () => "482915"),
    claimLink: vi.fn(async () => (claims.length > 1 ? claims.shift() : claims[0])),
  };
  const onDone = vi.fn();
  render(
    <CloudSessionContext.Provider value={cloud as unknown as CloudSessionContextValue}>
      <JoinByCodeSection onDone={onDone} />
    </CloudSessionContext.Provider>,
  );
  fireEvent.click(screen.getByRole("button", { name: "Scan a code" }));
  return { cloud, onDone };
}

describe("joining by code", () => {
  beforeEach(() => {
    camera.state = "on";
    camera.retry.mockClear();
    core.cloudScanCode.mockReset();
    core.openAppSettings.mockClear();
  });

  it("joins once computer lets in", async () => {
    // The account comes from the scanned code.
    core.cloudScanCode.mockResolvedValue(PREVIEW);
    const { cloud, onDone } = renderSection(["waiting", "joined"]);

    expect(await screen.findByText("Join player?")).toBeTruthy();
    expect(screen.getByText(/vaultime\.example\.com/)).toBeTruthy();
    expect(cloud.joinLink).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Join" }));
    expect(await screen.findByText("Digits 4 8 2 9 1 5")).toBeTruthy();
    expect(cloud.joinLink).toHaveBeenCalledWith(PREVIEW.server);
    await waitFor(() => expect(onDone).toHaveBeenCalledWith("Signed in as player."));
    expect(cloud.claimLink).toHaveBeenCalledTimes(2);
  });

  it("says who signed in", async () => {
    // The account takes the section away as it comes in.
    core.cloudScanCode.mockResolvedValue(PREVIEW);
    const onDone = vi.fn();
    function Page() {
      const [signedIn, setSignedIn] = useState(false);
      const cloud = {
        joinLink: async () => "482915",
        claimLink: async () => {
          flushSync(() => setSignedIn(true));
          return "joined";
        },
      };
      return (
        <CloudSessionContext.Provider value={cloud as unknown as CloudSessionContextValue}>
          {signedIn ? <p>Signed in</p> : <JoinByCodeSection onDone={onDone} />}
        </CloudSessionContext.Provider>
      );
    }
    render(<Page />);
    fireEvent.click(screen.getByRole("button", { name: "Scan a code" }));
    fireEvent.click(await screen.findByRole("button", { name: "Join" }));
    await waitFor(() => expect(onDone).toHaveBeenCalledWith("Signed in as player."));
  });

  it("retried claim waits again", async () => {
    // The claim failed once, and Try again clears its message.
    core.cloudScanCode.mockResolvedValue(PREVIEW);
    const { cloud } = renderSection(["waiting"]);
    cloud.claimLink.mockRejectedValueOnce({ kind: "cloud", message: "the server could not answer." });
    fireEvent.click(await screen.findByRole("button", { name: "Join" }));
    fireEvent.click(await screen.findByRole("button", { name: "Try again" }));
    expect(await screen.findByText("Waiting for your computer")).toBeTruthy();
    expect(screen.queryByText("The server could not answer.")).toBeNull();
  });

  it("ended link scans again", async () => {
    core.cloudScanCode.mockResolvedValue(PREVIEW);
    renderSection(["ended"]);
    fireEvent.click(await screen.findByRole("button", { name: "Join" }));
    expect(await screen.findByText("The code ended")).toBeTruthy();

    fireEvent.click(screen.getByRole("button", { name: "Scan again" }));
    expect(await screen.findByText("Join player?")).toBeTruthy();
    expect(core.cloudScanCode).toHaveBeenCalledTimes(2);
  });

  it("keeps scanning past other codes", async () => {
    // The code belongs to something other than Vaultime.
    core.cloudScanCode.mockRejectedValue({ kind: "invalid", message: "That is no code of Vaultime." });
    renderSection(["waiting"]);
    expect(await screen.findByText("That is no code of Vaultime.")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Join" })).toBeNull();
  });

  it("refused home network opens settings", async () => {
    // Android keeps Vaultime from the server at home, and Join stays.
    core.cloudScanCode.mockResolvedValue(PREVIEW);
    const { cloud } = renderSection(["waiting"], "refused");
    cloud.joinLink.mockRejectedValueOnce(new Error("Android keeps Vaultime from your server at home."));
    fireEvent.click(await screen.findByRole("button", { name: "Join" }));
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(core.openAppSettings).toHaveBeenCalledOnce();
    expect(screen.getByRole("button", { name: "Join" })).toBeTruthy();
  });

  it("refused camera opens settings", async () => {
    camera.state = "refused";
    renderSection(["waiting"]);
    fireEvent.click(await screen.findByRole("button", { name: "Open settings" }));
    expect(core.openAppSettings).toHaveBeenCalledOnce();
    expect(core.cloudScanCode).not.toHaveBeenCalled();
  });

  it("held camera offers retry", async () => {
    // Another app holds the camera, which the player closes first.
    camera.state = "held";
    renderSection(["waiting"]);
    expect(await screen.findByText("Another app uses the camera. Close it, then try again.")).toBeTruthy();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    expect(camera.retry).toHaveBeenCalledOnce();
  });

  it.each(["refused", "held", "failed", "missing"])("names password when camera %s", async (state) => {
    camera.state = state;
    renderSection(["waiting"]);
    expect(
      await screen.findByText("You can sign in with your password instead: close this and connect under Your server."),
    ).toBeTruthy();
    expect(core.cloudScanCode).not.toHaveBeenCalled();
  });
});
