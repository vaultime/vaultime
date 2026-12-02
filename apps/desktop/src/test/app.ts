// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { createElement, useEffect } from "react";
import { render } from "@testing-library/react";
import { MemoryRouter, useNavigate, type NavigateFunction } from "react-router";
import { App } from "@/App";
import { AppProviders } from "@/AppProviders";

// Pages and the sample data draw art on canvases, which happy-dom leaves
// without a drawing context. One that draws nothing is enough here.
function blankContext(canvas: HTMLCanvasElement) {
  const fixed: Record<PropertyKey, unknown> = {
    canvas,
    measureText: (text: string) => ({ width: text.length * 6 }),
    getImageData: (_x: number, _y: number, width: number, height: number) => ({
      data: new Uint8ClampedArray(Math.max(1, width * height) * 4),
      width,
      height,
    }),
    createLinearGradient: () => ({ addColorStop() {} }),
    createRadialGradient: () => ({ addColorStop() {} }),
    createPattern: () => ({}),
  };
  return new Proxy(fixed, {
    get: (target, key) => (key in target ? target[key] : () => {}),
    set: (target, key, value) => {
      target[key] = value;
      return true;
    },
  });
}

/** Commands of the core that fail while they are in here. */
export const failing = new Set<string>();

/**
 * Sets the document up for the whole app on the sample data and the core's
 * commands of the browser preview, picked by the address as the preview's
 * are, like `?android=1`.
 */
export async function loadSampleData(search = "") {
  HTMLCanvasElement.prototype.getContext = function getContext(this: HTMLCanvasElement) {
    return blankContext(this);
  } as never;
  HTMLCanvasElement.prototype.toDataURL = () => "data:image/png;base64,";
  // Titles fit themselves again once the fonts are in, which happy-dom has none of.
  Object.defineProperty(document, "fonts", { value: { ready: Promise.resolve() }, configurable: true });
  window.history.replaceState(null, "", `/${search}`);
  await import("@/dev/mock-ipc");
  const internals = (window as unknown as { __TAURI_INTERNALS__: { invoke: (cmd: string, ...rest: unknown[]) => unknown } })
    .__TAURI_INTERNALS__;
  const answer = internals.invoke;
  internals.invoke = (cmd, ...rest) => (failing.has(cmd) ? Promise.reject(`${cmd} failed`) : answer(cmd, ...rest));
}

const router: { navigate: NavigateFunction } = { navigate: () => {} };

/** Keeps the router's navigate, for back and forward the test asks for. */
function Navigator() {
  const navigate = useNavigate();
  useEffect(() => {
    router.navigate = navigate;
  }, [navigate]);
  return null;
}

/** The whole app at `path`, with a navigate that goes where the test asks, `-1` for back. */
export function openApp(path: string) {
  const rendered = render(
    createElement(
      MemoryRouter,
      { initialEntries: [path] },
      createElement(Navigator),
      createElement(AppProviders, null, createElement(App)),
    ),
  );
  return { ...rendered, navigate: (to: string | number) => void router.navigate(to as never) };
}
