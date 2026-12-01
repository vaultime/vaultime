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
  it("asks for a code that is missing", () => {
    expect(signupCodeProblem("  ")).toBe("Enter the sign-up code.");
    expect(signupCodeProblem("river-lantern-42")).toBeNull();
  });
});

describe("usernameProblem", () => {
  it("takes what the server takes for a new account", () => {
    expect(usernameProblem("   ")).toBe("Choose a username.");
    expect(usernameProblem("ab")).toBe("Use 3 to 64 letters, digits, dots, dashes or underscores.");
    expect(usernameProblem("a".repeat(65))).not.toBeNull();
    expect(usernameProblem("anna@example.com")).not.toBeNull();
    expect(usernameProblem("anna maria")).not.toBeNull();
    expect(usernameProblem(" Anna.M-2_x ")).toBeNull();
  });

  it("asks only for a name of an account there already is, as older ones are emails", () => {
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

  it("counts characters like the core, an emoji once", () => {
    expect(newPasswordProblem("🎮a🎲bcdefghijkl")).toBe("Use at least 15 characters. This one has 14.");
    expect(newPasswordProblem("🎮a🎲bcdefghijklm")).toBeNull();
  });

  it("refuses a long password made of a few characters, as the core does", () => {
    expect(newPasswordProblem("abab".repeat(5))).toBe("This password repeats too few characters. Use more different ones.");
    expect(newPasswordProblem("abcde".repeat(3))).toBeNull();
  });
});

describe("repeatProblem", () => {
  it("asks for the second entry and compares it exactly", () => {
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
  it("names the first field in order that has a problem", () => {
    expect(firstProblem({ username: null, password: "Enter your password.", again: "Enter it again." })).toBe("password");
    expect(firstProblem({ username: null, password: null })).toBeNull();
  });
});
