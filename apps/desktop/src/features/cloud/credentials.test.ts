// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { describe, expect, it } from "vitest";
import {
  enteredPasswordProblem,
  enteredUsernameProblem,
  firstProblem,
  newPasswordProblem,
  repeatProblem,
  signupCodeProblem,
  usernameProblem,
} from "@/features/cloud/credentials";

describe("sign-up codes", () => {
  it("asks for missing code", () => {
    expect(signupCodeProblem("  ")).toBe("Enter the sign-up code.");
    expect(signupCodeProblem("river-lantern-42")).toBeNull();
  });
});

describe("usernameProblem", () => {
  it("matches server username rules", () => {
    // A new account's username follows the rules of the server.
    expect(usernameProblem("   ")).toBe("Choose a username.");
    expect(usernameProblem("ab")).toBe("Use 3 to 64 letters, digits, dots, dashes or underscores.");
    expect(usernameProblem("a".repeat(65))).not.toBeNull();
    expect(usernameProblem("anna@example.com")).not.toBeNull();
    expect(usernameProblem("anna maria")).not.toBeNull();
    expect(usernameProblem(" Anna.M-2_x ")).toBeNull();
  });

  it("takes any existing username", () => {
    // Older accounts have emails as their usernames.
    expect(enteredUsernameProblem(" ")).toBe("Enter your username.");
    expect(enteredUsernameProblem("anna@example.com")).toBeNull();
  });
});

describe("newPasswordProblem", () => {
  it("says how many characters are missing", () => {
    expect(newPasswordProblem("")).toBe("Choose a password.");
    expect(newPasswordProblem("short")).toBe("Use at least 15 characters. This one has 5.");
    expect(newPasswordProblem("four words in a row")).toBeNull();
  });

  it("counts characters like core", () => {
    // An emoji counts as one character.
    expect(newPasswordProblem("🎮a🎲bcdefghijkl")).toBe("Use at least 15 characters. This one has 14.");
    expect(newPasswordProblem("🎮a🎲bcdefghijklm")).toBeNull();
  });

  it("refuses repetitive long password", () => {
    // The core refuses a password of few distinct characters too.
    expect(newPasswordProblem("abab".repeat(5))).toBe("This password repeats too few characters. Use more different ones.");
    expect(newPasswordProblem("abcde".repeat(3))).toBeNull();
  });
});

describe("repeatProblem", () => {
  it("compares second entry exactly", () => {
    // An empty second entry asks to enter the password again.
    expect(repeatProblem("secret value", "", "new password")).toBe("Enter the new password again.");
    expect(repeatProblem("secret value", "secret value ", "new password")).toBe(
      "This does not match the new password above.",
    );
    expect(repeatProblem("secret value", "secret value", "new password")).toBeNull();
  });
});

describe("single checks", () => {
  it("only need something entered", () => {
    expect(enteredPasswordProblem("")).toBe("Enter your password.");
    expect(enteredPasswordProblem("", "current password")).toBe("Enter your current password.");
    expect(enteredPasswordProblem("x")).toBeNull();
  });
});

describe("firstProblem", () => {
  it("names first field with problem", () => {
    expect(firstProblem({ username: null, password: "Enter your password.", again: "Enter it again." })).toBe("password");
    expect(firstProblem({ username: null, password: null })).toBeNull();
  });
});
