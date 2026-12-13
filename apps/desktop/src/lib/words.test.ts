// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import { normalizeIntegrityStatus } from "./integrity";
import { capitalize, numberWords, platformName, sentence, shareWords, whichPc } from "./words";

describe("shareWords", () => {
  it("names share by nearest fraction", () => {
    expect(shareWords(0.5)).toBe("about half");
    expect(shareWords(0.29)).toBe("almost a third");
    expect(shareWords(0.4)).toBe("more than a third");
    expect(shareWords(0.55)).toBe("more than half");
    expect(shareWords(0.23)).toBe("almost a quarter");
    expect(shareWords(0.22)).toBe("more than a fifth");
    expect(shareWords(0.1)).toBe("about a tenth");
  });

  it("words shares near the ends", () => {
    // Near the ends a share reads most, nearly all or a small part.
    expect(shareWords(0.6)).toBe("most");
    expect(shareWords(0.95)).toBe("nearly all");
    expect(shareWords(0.99)).toBe("nearly all");
    expect(shareWords(1)).toBe("all");
    expect(shareWords(0.03)).toBe("a small part");
  });
});

describe("whichPc", () => {
  it("names this PC once known", () => {
    // Without an id yet it names no PC.
    expect(whichPc("a", "a")).toBe("this PC");
    expect(whichPc("b", "a")).toBe("another PC");
    expect(whichPc("a", null)).toBeNull();
    expect(whichPc(undefined, "a")).toBeNull();
  });
});

describe("numberWords", () => {
  it("spells numbers up to 999", () => {
    expect(numberWords(0)).toBe("zero");
    expect(numberWords(13)).toBe("thirteen");
    expect(numberWords(40)).toBe("forty");
    expect(numberWords(42)).toBe("forty-two");
    expect(numberWords(100)).toBe("one hundred");
    expect(numberWords(142)).toBe("one hundred forty-two");
    expect(numberWords(999)).toBe("nine hundred ninety-nine");
    expect(numberWords(7.9)).toBe("seven");
  });

  it("uses digits above that", () => {
    expect(numberWords(1000)).toMatch(/^1\D?000$/);
  });

  it("capitalizes the first letter", () => {
    expect(capitalize("twenty hours")).toBe("Twenty hours");
  });

  it("names systems as they write themselves", () => {
    expect(platformName("macos")).toBe("macOS");
    expect(platformName("android")).toBe("Android");
    expect(platformName("freebsd")).toBe("Freebsd");
    expect(platformName("", "this system")).toBe("this system");
  });

  it("makes message a sentence once", () => {
    expect(sentence("invalid email or password")).toBe("Invalid email or password.");
    expect(sentence("Already done.")).toBe("Already done.");
    expect(sentence("really? ")).toBe("Really?");
  });
});

describe("normalizeIntegrityStatus", () => {
  it("accepts the known labels only", () => {
    expect(normalizeIntegrityStatus(" Suspicious ")).toBe("suspicious");
    expect(normalizeIntegrityStatus("recovered")).toBe("recovered");
    expect(normalizeIntegrityStatus("verified")).toBe("local");
    expect(normalizeIntegrityStatus(null)).toBe("local");
  });
});
