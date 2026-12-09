// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { type RefObject, useCallback, useEffect, useEffectEvent, useRef, useState } from "react";
import { SCAN_FRAME_MS, SCAN_FRAME_WIDTH_PX } from "@/lib/constants";

/**
 * How the camera goes: starting, showing, refused by the player, held by
 * another app, there but not started, or missing.
 */
export type CameraState = "starting" | "on" | "refused" | "held" | "failed" | "missing";

/** The states a later start may change, so coming back to Vaultime starts the camera again. */
const TRY_AGAIN_STATES: ReadonlySet<CameraState> = new Set(["refused", "held", "failed"]);

/** The light of each pixel of an RGBA frame, with the weights of BT.601 out of 256. */
export function lumaOf(rgba: Uint8ClampedArray): Uint8Array {
  const luma = new Uint8Array(rgba.length / 4);
  for (let pixel = 0; pixel < luma.length; pixel += 1) {
    const at = pixel * 4;
    luma[pixel] = (rgba[at] * 77 + rgba[at + 1] * 150 + rgba[at + 2] * 29) >> 8;
  }
  return luma;
}

/** Bytes a call of `String.fromCharCode` takes at once, below the limit of arguments. */
const BASE64_CHUNK = 0x8000;

/** Bytes as base64, the form the core reads frames in on every platform. */
export function base64Of(bytes: Uint8Array): string {
  let text = "";
  for (let start = 0; start < bytes.length; start += BASE64_CHUNK) {
    text += String.fromCharCode(...bytes.subarray(start, start + BASE64_CHUNK));
  }
  return btoa(text);
}

function stop(stream: MediaStream) {
  for (const track of stream.getTracks()) track.stop();
}

/**
 * Why the camera did not start, by the name of what `getUserMedia` threw:
 * the player refused it, another app holds it, it did not start, or there
 * is none.
 */
function cameraFailure(error: unknown): CameraState {
  switch (error instanceof DOMException ? error.name : "") {
    case "NotAllowedError":
      return "refused";
    case "NotReadableError":
      return "held";
    case "AbortError":
      return "failed";
    default:
      return "missing";
  }
}

/** The camera of `useCameraFrames`. */
export interface CameraFrames {
  video: RefObject<HTMLVideoElement | null>;
  camera: CameraState;
  /** Starts the camera again, as once the app that held it let it go. */
  retry: () => void;
}

/**
 * Shows the back camera in the video element of the returned ref while
 * `active` and hands `read` a grey frame as base64, `width` pixels a row,
 * every SCAN_FRAME_MS until it returns true.
 */
export function useCameraFrames(active: boolean, read: (luma: string, width: number) => Promise<boolean>): CameraFrames {
  const video = useRef<HTMLVideoElement>(null);
  const [state, setState] = useState<CameraState>("starting");
  // Counts starts, so the camera starts again after a refusal or once another app let it go.
  const [attempt, setAttempt] = useState(0);
  const supported = typeof navigator !== "undefined" && typeof navigator.mediaDevices?.getUserMedia === "function";
  const onFrame = useEffectEvent(read);
  const retry = useCallback(() => {
    setState("starting");
    setAttempt((count) => count + 1);
  }, []);

  // Android asks no more once refused, so the player allows the camera in
  // its settings, and coming back from there starts it again, as does coming
  // back from the apps that held it. Only a return after that counts, as
  // Android's own question may hide the page too.
  useEffect(() => {
    if (!TRY_AGAIN_STATES.has(state)) return;
    let left = false;
    const again = () => {
      if (document.visibilityState !== "visible") {
        left = true;
        return;
      }
      if (left) retry();
    };
    document.addEventListener("visibilitychange", again);
    return () => document.removeEventListener("visibilitychange", again);
  }, [state, retry]);

  useEffect(() => {
    if (!active || !supported) return;
    let stopped = false;
    let stream: MediaStream | null = null;
    let timer = 0;
    const canvas = document.createElement("canvas");
    const context = canvas.getContext("2d", { willReadFrequently: true });

    const tick = async () => {
      const element = video.current;
      if (stopped) return;
      if (element && context && element.videoWidth > 0) {
        const width = Math.min(SCAN_FRAME_WIDTH_PX, element.videoWidth);
        const height = Math.round((element.videoHeight * width) / element.videoWidth);
        canvas.width = width;
        canvas.height = height;
        context.drawImage(element, 0, 0, width, height);
        const done = await onFrame(base64Of(lumaOf(context.getImageData(0, 0, width, height).data)), width);
        if (done || stopped) return;
      }
      timer = window.setTimeout(() => void tick(), SCAN_FRAME_MS);
    };

    const start = async () => {
      try {
        stream = await navigator.mediaDevices.getUserMedia({ video: { facingMode: { ideal: "environment" } } });
      } catch (error) {
        if (!stopped) setState(cameraFailure(error));
        return;
      }
      if (stopped) {
        stop(stream);
        return;
      }
      const element = video.current;
      if (element) {
        element.srcObject = stream;
        try {
          await element.play();
        } catch {
          // A picture that never plays leaves a black frame, so it fails with a way to try again.
          stop(stream);
          stream = null;
          if (!stopped) setState("failed");
          return;
        }
        // Left while the picture started: the stream is stopped already.
        if (stopped) return;
      }
      setState("on");
      timer = window.setTimeout(() => void tick(), SCAN_FRAME_MS);
    };

    void start();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      if (stream) stop(stream);
    };
  }, [active, supported, attempt]);

  return { video, camera: supported ? state : "missing", retry };
}
