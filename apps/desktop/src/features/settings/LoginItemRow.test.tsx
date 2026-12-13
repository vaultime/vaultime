// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { disableAutostart, enableAutostart, loginItem, openLoginItems } from "@/lib/platform";
import type { LoginItem } from "@/lib/types";
import { LoginItemRow } from "./LoginItemRow";

vi.mock("@/lib/platform", async (original) => ({
  ...(await original<object>()),
  enableAutostart: vi.fn(async () => {}),
  disableAutostart: vi.fn(async () => {}),
  loginItem: vi.fn(async (): Promise<LoginItem> => "on"),
  openLoginItems: vi.fn(async () => {}),
}));

const onError = vi.fn();

function renderRow(initial: LoginItem | null, readError: string | null = null) {
  render(
    <LoginItemRow
      initial={initial}
      readError={readError}
      label="Start when you log in"
      hint="Starts in the tray."
      onError={onError}
    />,
  );
}

const loginSwitch = () => screen.getByRole("switch", { name: /Start when you log in/ });

describe("LoginItemRow", () => {
  beforeEach(() => vi.clearAllMocks());

  it("says a failed read", async () => {
    renderRow(null, "The session bus did not answer");
    expect(screen.getByRole("alert").textContent).toContain("The session bus did not answer");
    // Inside the paragraph of the row's hint, where no other paragraph may go.
    expect(document.querySelector("p p")).toBeNull();
    expect(screen.queryByRole("switch")).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Try again" }));
    await waitFor(() => expect(loginSwitch().getAttribute("aria-checked")).toBe("true"));
  });

  it("toggles login item", async () => {
    // The switch shows what the system reports after each change.
    renderRow("off");
    fireEvent.click(loginSwitch());
    await waitFor(() => expect(loginItem).toHaveBeenCalledOnce());
    expect(enableAutostart).toHaveBeenCalledOnce();
    expect(loginSwitch().getAttribute("aria-checked")).toBe("true");

    vi.mocked(loginItem).mockResolvedValueOnce("off");
    fireEvent.click(loginSwitch());
    await waitFor(() => expect(loginItem).toHaveBeenCalledTimes(2));
    expect(disableAutostart).toHaveBeenCalledOnce();
    expect(loginSwitch().getAttribute("aria-checked")).toBe("false");
  });

  it("blocked item opens System Settings", async () => {
    // While macOS blocks it, coming back to the window reads it again.
    const listens = vi.spyOn(window, "addEventListener");
    vi.mocked(loginItem).mockResolvedValueOnce("blocked");
    renderRow("off");
    fireEvent.click(loginSwitch());
    fireEvent.click(await screen.findByRole("button", { name: "Open Login Items" }));
    expect(openLoginItems).toHaveBeenCalledOnce();
    expect(screen.getByText(/Allow it in System Settings, General, Login Items\./)).toBeTruthy();

    // React may start listening a moment after it drew the button, and a
    // focus before that would go unheard, which no player is quick enough for.
    await waitFor(() => expect(listens).toHaveBeenCalledWith("focus", expect.any(Function)));
    listens.mockRestore();
    act(() => {
      window.dispatchEvent(new Event("focus"));
    });
    expect((await screen.findByRole("switch", { name: /Start when you log in/ })).getAttribute("aria-checked")).toBe("true");
  });

  it("moved copy cannot start", () => {
    // The copy macOS moved needs to go to Applications first.
    renderRow("moved");
    expect(loginSwitch().hasAttribute("data-disabled")).toBe(true);
    expect(screen.getByText(/Move Vaultime to Applications and open it from there\./)).toBeTruthy();
  });

  it("failed change turns back", async () => {
    // The switch says why, and the system is not read again.
    vi.mocked(enableAutostart).mockRejectedValueOnce(new Error("the login item could not be written"));
    renderRow("off");
    fireEvent.click(loginSwitch());
    await waitFor(() => expect(onError).toHaveBeenCalledWith(expect.stringContaining("could not be written")));
    expect(loginSwitch().getAttribute("aria-checked")).toBe("false");
    expect(loginItem).not.toHaveBeenCalled();
  });
});
