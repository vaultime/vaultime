// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, renderHook, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { useCameraFrames } from "./scan";

function setVisibility(state: DocumentVisibilityState) {
  Object.defineProperty(document, "visibilityState", { configurable: true, get: () => state });
  document.dispatchEvent(new Event("visibilitychange"));
}

describe("the camera", () => {
  afterEach(() => setVisibility("visible"));

  it("starts again once the player allowed it in Android's settings", async () => {
    const stream = { getTracks: () => [] } as unknown as MediaStream;
    const getUserMedia = vi
      .fn()
      .mockRejectedValueOnce(new DOMException("Permission denied", "NotAllowedError"))
      .mockResolvedValue(stream);
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia }, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    await waitFor(() => expect(result.current.camera).toBe("refused"));
    // The page coming back from Android's own question asks no second time.
    act(() => setVisibility("visible"));
    expect(getUserMedia).toHaveBeenCalledOnce();

    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await waitFor(() => expect(result.current.camera).toBe("on"));
    expect(getUserMedia).toHaveBeenCalledTimes(2);
  });
});
