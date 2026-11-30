// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import core from "../../src-tauri/src/lib.rs?raw";
import wrappers from "./tauri.ts?raw";

// The mock answers commands in more than one of its modules.
const mockFiles = import.meta.glob<string>(["../dev/**/*.ts", "!../dev/**/*.test.ts"], {
  query: "?raw",
  import: "default",
  eager: true,
});

function handled(source: string): string[] {
  const marker = "generate_handler![";
  // Without attributes like #[cfg(desktop)], whose brackets end no list.
  const rest = source
    .slice(source.indexOf(marker) + marker.length)
    .replace(/#\[[^\]]*\]/g, "");
  const list = rest.slice(0, rest.indexOf("]"));
  return list
    .split(",")
    .map((entry) => entry.trim().split("::").pop() ?? "")
    .filter(Boolean);
}

function invoked(source: string): string[] {
  return [...source.matchAll(/invoke(?:<[\s\S]*?>)?\(\s*"([a-z0-9_]+)"/g)].map((match) => match[1]);
}

function mocked(source: string): string[] {
  return [...source.matchAll(/case "([a-z0-9_]+)":/g)].map((match) => match[1]);
}

const sorted = (names: string[]) => [...new Set(names)].sort();

describe("commands of the core", () => {
  it("are the ones the pages call", () => {
    const names = handled(core);
    expect(names.length).toBeGreaterThan(100);
    expect(sorted(invoked(wrappers))).toEqual(sorted(names));
  });

  it("are the only ones the mock answers", () => {
    expect(Object.keys(mockFiles)).toContain("../dev/mock-ipc.ts");
    const known = new Set(handled(core));
    const mock = Object.values(mockFiles).join("\n");
    expect(sorted(mocked(mock)).filter((name) => !known.has(name))).toEqual([]);
  });
});
