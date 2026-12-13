// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";

import css from "../index.css?raw";
import { cn, describeError, TEXT_SIZES } from "./utils";

// Tailwind's own sizes, which the theme grows and tailwind-merge knows already.
const TAILWIND_SIZES = ["xs", "sm", "base", "lg", "xl", "2xl"];

describe("cn", () => {
  it("knows every theme text size", () => {
    // A size set again for touch screens counts once.
    const sizes = [...new Set([...css.matchAll(/^\s*--text-([a-z0-9-]+):/gm)].map((match) => match[1]))];
    expect(sizes.filter((size) => !TAILWIND_SIZES.includes(size))).toEqual(TEXT_SIZES);
  });

  it("later text size wins", () => {
    // A text color stays beside a named size.
    expect(cn("text-faint text-meta")).toBe("text-faint text-meta");
    expect(cn("text-sm text-faint", "text-nav")).toBe("text-faint text-nav");
  });
});

describe("errors", () => {
  it("read messages of every kind", () => {
    // They come from the core, from throws and as plain values.
    expect(describeError({ kind: "not_found", message: "it is no longer there" })).toBe("It is no longer there");
    expect(describeError(new Error("broken pipe"))).toBe("Broken pipe");
    expect(describeError("the database is locked")).toBe("The database is locked");
  });
});
