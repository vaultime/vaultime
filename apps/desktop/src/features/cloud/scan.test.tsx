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

  it("tells a camera another app holds from a missing one and starts it again once it is free", async () => {
    const stream = { getTracks: () => [] } as unknown as MediaStream;
    const getUserMedia = vi
      .fn()
      .mockRejectedValueOnce(new DOMException("Could not start video source", "NotReadableError"))
      .mockRejectedValueOnce(new DOMException("Could not start video source", "NotReadableError"))
      .mockResolvedValue(stream);
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia }, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    await waitFor(() => expect(result.current.camera).toBe("held"));

    // Back from the app that held it.
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(2));
    await waitFor(() => expect(result.current.camera).toBe("held"));

    act(() => result.current.retry());
    await waitFor(() => expect(result.current.camera).toBe("on"));
    expect(getUserMedia).toHaveBeenCalledTimes(3);
  });

  it("tells a camera that did not start from a held one and starts it again on the way back", async () => {
    const stream = { getTracks: () => [] } as unknown as MediaStream;
    const getUserMedia = vi
      .fn()
      .mockRejectedValueOnce(new DOMException("Timeout starting video source", "AbortError"))
      .mockResolvedValue(stream);
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia }, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    await waitFor(() => expect(result.current.camera).toBe("failed"));

    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    await waitFor(() => expect(result.current.camera).toBe("on"));
    expect(getUserMedia).toHaveBeenCalledTimes(2);
  });

  it("says a device without a camera has none, and looks no second time", async () => {
    const getUserMedia = vi.fn().mockRejectedValue(new DOMException("Requested device not found", "NotFoundError"));
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia }, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    await waitFor(() => expect(result.current.camera).toBe("missing"));
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    expect(getUserMedia).toHaveBeenCalledOnce();
  });

  it("says a page that cannot reach cameras has none", () => {
    Object.defineProperty(navigator, "mediaDevices", { value: undefined, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    expect(result.current.camera).toBe("missing");
  });
});
