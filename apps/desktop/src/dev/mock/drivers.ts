// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Steps that fill in forms and press buttons once the app has rendered, as
// the URL parameters ask.

import { params } from "@/dev/mock/scenario";
import { MAC } from "@/lib/platform";
import { MOCK_CLOUD_PASSWORD, MOCK_RECOVERY_KEY, MOCK_SIGNUP_CODE, mockCodeRequired } from "@/dev/mock/cloud";

/** Types into a React controlled input. */
function typeInto(id: string, value: string) {
  const input = document.getElementById(id);
  if (!(input instanceof HTMLInputElement)) return;
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, value);
  input.dispatchEvent(new Event("input", { bubbles: true }));
}

function clickButton(text: string) {
  [...document.querySelectorAll("button")].find((button) => button.textContent?.trim() === text)?.click();
}

/**
 * Hands what `find` finds to `act` once the page shows it, looking again
 * every tenth of a second for ten seconds, as a busy PC renders late.
 */
function whenShown<T>(find: () => T | undefined, act: (found: T) => void) {
  let tries = 100;
  const look = () => {
    const found = find();
    if (found) act(found);
    else if (--tries > 0) setTimeout(look, 100);
  };
  look();
}

const passwordStep = params.get("password");
if (passwordStep) {
  setTimeout(() => clickButton("Change password"), 800);
  if (passwordStep !== "open") {
    const next = passwordStep === "short" ? "short" : "a brand new passphrase";
    setTimeout(() => {
      typeInto("cloud-current-password", passwordStep === "wrong" ? "not my password" : MOCK_CLOUD_PASSWORD);
      typeInto("cloud-new-password", next);
      typeInto("cloud-new-password-confirm", passwordStep === "mismatch" ? `${next}!` : next);
    }, 1200);
    setTimeout(() => {
      const dialog = document.querySelector("[role=dialog]");
      [...(dialog?.querySelectorAll("button") ?? [])].find((button) => button.textContent?.trim() === "Change password")?.click();
    }, 1600);
  }
}

// Opens the dialog of a new recovery key, and with "made" makes one, which shows it.
const recoveryStep = params.get("recovery");
if (recoveryStep) {
  setTimeout(() => clickButton("New recovery key"), 800);
  if (recoveryStep === "made") {
    setTimeout(() => typeInto("cloud-recovery-password", MOCK_CLOUD_PASSWORD), 1200);
    setTimeout(() => clickButton("Make a new key"), 1600);
  }
}

const signInStep = params.get("signin");
if (signInStep) {
  setTimeout(() => {
    if (signInStep !== "empty") {
      typeInto("cloud-login-username", "player");
      typeInto("cloud-login-password", signInStep === "wrong" ? "not my password" : MOCK_CLOUD_PASSWORD);
    }
  }, 800);
  setTimeout(() => clickButton("Sign in"), 1200);
}

const signUpStep = params.get("signup");
if (signUpStep) {
  setTimeout(() => {
    document.getElementById("cloud-signup-username")?.scrollIntoView();
    if (signUpStep !== "empty") {
      if (mockCodeRequired) {
        typeInto("cloud-signup-code", signUpStep === "code" ? MOCK_SIGNUP_CODE : "guess-1234");
      }
      const password = signUpStep === "short" ? "short" : MOCK_CLOUD_PASSWORD;
      typeInto("cloud-signup-username", "player");
      typeInto("cloud-signup-password", password);
      typeInto("cloud-signup-password-confirm", password);
    }
  }, 800);
  setTimeout(() => clickButton("Create account"), 1200);
}

const recoverStep = params.get("recover");
if (recoverStep) {
  setTimeout(() => clickButton("Forgot your password?"), 800);
  if (recoverStep !== "open") {
    setTimeout(() => {
      typeInto("cloud-recover-username", "player");
      typeInto("cloud-recover-key", recoverStep === "wrong" ? "AAAA-BBBB-CCCC-DDDD-EEEE-FFFF-GGGG" : MOCK_RECOVERY_KEY);
      typeInto("cloud-recover-password", "a brand new passphrase");
      typeInto("cloud-recover-password-confirm", "a brand new passphrase");
    }, 1200);
    setTimeout(() => clickButton("Set the new password"), 1600);
  }
}

// ?scan=1 presses "Start the scan" in the discover dialog, open it with ?discover=1.
if (params.get("scan") === "1") {
  whenShown(
    () => [...document.querySelectorAll("button")].find((button) => button.textContent?.includes("Start the scan")),
    (start) => start.click(),
  );
  // ?same=1 then scrolls to the game marked as another install of a library game.
  if (params.get("same") === "1") {
    whenShown(
      () => [...document.querySelectorAll("label")].find((label) => label.textContent?.startsWith("Same game as")),
      (marked) => marked.scrollIntoView({ block: "center" }),
    );
  }
}

// ?palette=1 opens the command palette once the app has rendered, with Command on a Mac.
if (params.get("palette") === "1") {
  setTimeout(() => window.dispatchEvent(new KeyboardEvent("keydown", { key: "k", ctrlKey: !MAC, metaKey: MAC })), 500);
  // ?search=<words> types them into it.
  const words = params.get("search");
  if (words) {
    whenShown(
      () => document.querySelector<HTMLInputElement>("[data-palette] input") ?? undefined,
      (input) => {
        Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")?.set?.call(input, words);
        input.dispatchEvent(new Event("input", { bubbles: true }));
      },
    );
  }
}

// Picks a format and switches of the card of a year or a month once it is open.
const shareFormat = params.get("shareformat");
const sharing = params.get("share") === "1" || params.get("share") === "month";
if (sharing && (shareFormat || params.get("sharegames") === "0")) {
  setTimeout(() => {
    const dialog = document.querySelector("[role=dialog]");
    const radio = [...(dialog?.querySelectorAll<HTMLElement>("[role=radio]") ?? [])].find(
      (candidate) => candidate.textContent?.toLowerCase().startsWith(shareFormat ?? ""),
    );
    if (shareFormat) radio?.click();
    if (params.get("sharegames") === "0") dialog?.querySelector<HTMLElement>("#share-games")?.click();
  }, 900);
}

// Cover groups on a game page: ?delete=<n> presses the delete button of the
// n-th image, ?confirm=1 then confirms, and ?focus=delete puts the keyboard
// focus on the first one.
const deleteStep = params.get("delete");
if (deleteStep || params.get("focus") === "delete") {
  setTimeout(() => {
    const section = [...document.querySelectorAll("section")].find((candidate) => candidate.querySelector("h2")?.textContent === "Cover");
    const buttons = [...(section?.querySelectorAll<HTMLButtonElement>('button[aria-label^="Delete "]') ?? [])];
    if (deleteStep) buttons[Number(deleteStep) - 1]?.click();
    else buttons[0]?.focus();
  }, 900);
  // ?confirm=1 then answers the question with Delete.
  if (params.has("confirm")) {
    setTimeout(() => {
      [...document.querySelectorAll("button")].find((button) => button.textContent?.trim() === "Delete")?.click();
    }, 1500);
  }
}

const coverStep = params.get("cover");
if (coverStep) {
  const button = (label: string) => [...document.querySelectorAll("button")].find((candidate) => candidate.textContent?.trim() === label);
  whenShown(
    () => button(coverStep === "adjust" ? "Adjust" : "Add image"),
    (open) => {
      open.click();
      if (params.has("save")) setTimeout(() => button("Use as cover")?.click(), 800);
    },
  );
}

// ?chapter=<n> turns Year in games to its n-th chapter.
const chapterStep = Number(params.get("chapter"));
if (chapterStep > 0) {
  setTimeout(() => {
    const chapters = document.querySelector("ol[aria-label=Chapters]")?.querySelectorAll("button");
    chapters?.[chapterStep - 1]?.click();
  }, 900);
}
