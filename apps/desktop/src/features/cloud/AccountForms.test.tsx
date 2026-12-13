// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { describe, expect, it, vi } from "vitest";
import { CloudSessionContext, type CloudSessionContextValue } from "@/features/cloud/cloud-context";
import { RecoverForm, SignInForm, SignUpForm } from "./AccountForms";

const PASSWORD = "four words in a row";
const SERVER = "https://sync.example.com";
const KEY = "7KQ2-M9XT-RAH4-WP3N-ZD8B-VC6F-EJ1G";

function withCloud(cloud: Partial<CloudSessionContextValue>, form: React.ReactNode) {
  render(
    <CloudSessionContext.Provider value={cloud as unknown as CloudSessionContextValue}>{form}</CloudSessionContext.Provider>,
  );
}

function renderSignUp(codeRequired: boolean) {
  const signUp = vi.fn(async () => {});
  withCloud({ signUp }, <SignUpForm server={SERVER} codeRequired={codeRequired} onDone={vi.fn()} />);
  return { signUp };
}

function fill(label: string, value: string) {
  fireEvent.change(screen.getByLabelText(label), { target: { value } });
}

function fillAccount() {
  fill("Username", " Anna ");
  fill("Password", PASSWORD);
  fill("Password again", PASSWORD);
}

describe("SignUpForm", () => {
  it("asks for sign-up code", async () => {
    // The server needs a code, and the form sends it along once typed.
    const { signUp } = renderSignUp(true);
    fillAccount();
    fireEvent.click(screen.getByRole("button", { name: "Create account" }));
    expect(await screen.findByText("Enter the sign-up code.")).toBeTruthy();
    expect(signUp).not.toHaveBeenCalled();

    fill("Sign-up code", " river-lantern-42 ");
    fireEvent.click(screen.getByRole("button", { name: "Create account" }));
    await waitFor(() => expect(signUp).toHaveBeenCalledWith(SERVER, " Anna ", PASSWORD, "river-lantern-42"));
  });

  it("no code field without codes", async () => {
    const { signUp } = renderSignUp(false);
    expect(screen.queryByLabelText("Sign-up code")).toBeNull();
    fillAccount();
    fireEvent.click(screen.getByRole("button", { name: "Create account" }));
    await waitFor(() => expect(signUp).toHaveBeenCalledWith(SERVER, " Anna ", PASSWORD, null));
  });

  it("checks password before sending", async () => {
    // A password shorter than the core takes never reaches it.
    const { signUp } = renderSignUp(false);
    fill("Username", "anna");
    fill("Password", "short");
    fill("Password again", "short");
    fireEvent.click(screen.getByRole("button", { name: "Create account" }));
    expect(await screen.findByText("Use at least 15 characters. This one has 5.")).toBeTruthy();
    expect(signUp).not.toHaveBeenCalled();
  });
});

describe("SignInForm", () => {
  it("shows why sign-in failed", async () => {
    // The username goes to the core as typed, and its refusal shows.
    const signIn = vi.fn(async () => {
      throw { kind: "invalid", message: "the username or password is wrong." };
    });
    withCloud({ signIn }, <SignInForm server={SERVER} onDone={vi.fn()} />);
    fill("Username", "anna@example.com");
    fill("Password", "an old password");
    fireEvent.click(screen.getByRole("button", { name: "Sign in" }));
    expect(await screen.findByText("The username or password is wrong.")).toBeTruthy();
    expect(signIn).toHaveBeenCalledWith(SERVER, "anna@example.com", "an old password");
  });
});

describe("RecoverForm", () => {
  it("sets password with recovery key", async () => {
    const recover = vi.fn(async () => {});
    const onDone = vi.fn();
    withCloud({ recover }, <RecoverForm server={SERVER} onDone={onDone} />);
    fill("Username", "anna");
    fill("Recovery key", KEY.toLowerCase());
    fill("New password", PASSWORD);
    fill("New password again", PASSWORD);
    fireEvent.click(screen.getByRole("button", { name: "Set the new password" }));
    await waitFor(() => expect(recover).toHaveBeenCalledWith(SERVER, "anna", KEY.toLowerCase(), PASSWORD));
    expect(onDone).toHaveBeenCalledWith("New password set. Signed in as anna.");
  });
});
