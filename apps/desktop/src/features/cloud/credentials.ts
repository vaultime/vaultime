// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import {
  MIN_CLOUD_PASSWORD_CHARS,
  MIN_CLOUD_PASSWORD_DISTINCT_CHARS,
  USERNAME_MAX_CHARS,
  USERNAME_MIN_CHARS,
} from "@/lib/constants";

/** Characters the way the core counts them, so an emoji counts once. */
function countChars(value: string) {
  return [...value].length;
}

export const PASSWORD_HINT = `At least ${MIN_CLOUD_PASSWORD_CHARS} characters. A few words in a row are easy to remember. The server never sees it.`;
export const USERNAME_HINT = `${USERNAME_MIN_CHARS} to ${USERNAME_MAX_CHARS} letters, digits, dots, dashes or underscores.`;

export function signupCodeProblem(code: string): string | null {
  return code.trim() ? null : "Enter the sign-up code.";
}

/** For the username of a new account, as the server takes it. */
export function usernameProblem(username: string): string | null {
  const trimmed = username.trim();
  if (!trimmed) {
    return "Choose a username.";
  }
  const count = countChars(trimmed);
  if (count < USERNAME_MIN_CHARS || count > USERNAME_MAX_CHARS || !/^[A-Za-z0-9._-]+$/.test(trimmed)) {
    return `Use ${USERNAME_HINT.charAt(0).toLowerCase()}${USERNAME_HINT.slice(1)}`;
  }
  return null;
}

/** For the username of an account there already is, which only has to be there. */
export function enteredUsernameProblem(username: string): string | null {
  return username.trim() ? null : "Enter your username.";
}

/** For the password of a sign in, which only has to be there. */
export function enteredPasswordProblem(password: string, what = "password"): string | null {
  return password ? null : `Enter your ${what}.`;
}

/** For a password the player chooses now, as the core checks it. */
export function newPasswordProblem(password: string): string | null {
  if (!password) {
    return "Choose a password.";
  }
  const count = countChars(password);
  if (count < MIN_CLOUD_PASSWORD_CHARS) {
    return `Use at least ${MIN_CLOUD_PASSWORD_CHARS} characters. This one has ${count}.`;
  }
  if (new Set(password).size < MIN_CLOUD_PASSWORD_DISTINCT_CHARS) {
    return "This password repeats too few characters. Use more different ones.";
  }
  return null;
}

/** For the second entry of a password, `what` names the first. */
export function repeatProblem(first: string, again: string, what: string): string | null {
  if (!again) {
    return `Enter the ${what} again.`;
  }
  if (again !== first) {
    return `This does not match the ${what} above.`;
  }
  return null;
}

/** The id of the first field with a problem, to move the focus there. */
export function firstProblem(problems: Record<string, string | null>): string | null {
  return Object.entries(problems).find(([, problem]) => problem)?.[0] ?? null;
}
