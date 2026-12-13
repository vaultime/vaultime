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

  it("restarts once allowed in settings", async () => {
    // The player allowed the camera in Android's settings meanwhile.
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

  it("held camera restarts once free", async () => {
    // Another app holds the camera, which is not the same as a missing one.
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

  it("failed camera restarts on return", async () => {
    // A camera that did not start is no held one.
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

  it("fails a picture that never plays", async () => {
    const track = { stop: vi.fn() };
    const stream = { getTracks: () => [track] } as unknown as MediaStream;
    Object.defineProperty(navigator, "mediaDevices", {
      value: { getUserMedia: vi.fn().mockResolvedValue(stream) },
      configurable: true,
    });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    const play = vi.fn().mockRejectedValue(new DOMException("The play() request was interrupted", "AbortError"));
    // The element the page draws the camera into, there before the camera answers.
    result.current.video.current = { play, srcObject: null } as unknown as HTMLVideoElement;
    await waitFor(() => expect(result.current.camera).toBe("failed"));
    expect(play).toHaveBeenCalledOnce();
    expect(track.stop).toHaveBeenCalled();
  });

  it("stays off when left while starting", async () => {
    const track = { stop: vi.fn() };
    const stream = { getTracks: () => [track] } as unknown as MediaStream;
    Object.defineProperty(navigator, "mediaDevices", {
      value: { getUserMedia: vi.fn().mockResolvedValue(stream) },
      configurable: true,
    });
    const { result, rerender } = renderHook(({ active }) => useCameraFrames(active, async () => false), {
      initialProps: { active: true },
    });
    let played = () => {};
    const play = vi.fn(() => new Promise<void>((resolve) => (played = resolve)));
    result.current.video.current = { play, srcObject: null } as unknown as HTMLVideoElement;
    await waitFor(() => expect(play).toHaveBeenCalledOnce());

    rerender({ active: false });
    expect(track.stop).toHaveBeenCalled();
    await act(async () => played());
    expect(result.current.camera).toBe("starting");
  });

  it("missing camera looks once", async () => {
    // The device has no camera, so coming back asks no second time.
    const getUserMedia = vi.fn().mockRejectedValue(new DOMException("Requested device not found", "NotFoundError"));
    Object.defineProperty(navigator, "mediaDevices", { value: { getUserMedia }, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    await waitFor(() => expect(result.current.camera).toBe("missing"));
    act(() => setVisibility("hidden"));
    act(() => setVisibility("visible"));
    expect(getUserMedia).toHaveBeenCalledOnce();
  });

  it("no media devices means missing", () => {
    // The page cannot reach cameras at all.
    Object.defineProperty(navigator, "mediaDevices", { value: undefined, configurable: true });
    const { result } = renderHook(() => useCameraFrames(true, async () => false));
    expect(result.current.camera).toBe("missing");
  });
});
