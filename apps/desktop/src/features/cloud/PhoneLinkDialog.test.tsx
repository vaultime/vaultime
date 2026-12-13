// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import type { LinkStatus, OpenedLink } from "@/lib/types";
import { CloudSessionContext, type CloudSessionContextValue } from "./cloud-context";
import { PhoneLinkDialog } from "./PhoneLinkDialog";

const core = vi.hoisted(() => ({ protectWindow: vi.fn(async (protect: boolean) => protect) }));
vi.mock("@/lib/tauri", async (original) => ({ ...(await original<object>()), ...core }));
vi.mock("@/lib/constants", async (original) => ({ ...(await original<object>()), LINK_POLL_MS: 1 }));

const OPENED: OpenedLink = { text: "vaultime-link:1?test", rows: ["101", "010", "101"], expires_at: "" };
const ASKING: LinkStatus = { state: "asking", name: "Pixel 9", digits: "482915", unproven: false };

function renderDialog(answer: (approved: boolean) => LinkStatus) {
  let approved = false;
  const cloud = {
    openLink: vi.fn(async () => OPENED),
    linkStatus: vi.fn(async () => answer(approved)),
    approveLink: vi.fn(async () => {
      approved = true;
    }),
    closeLink: vi.fn(async () => {}),
  };
  const onJoined = vi.fn();
  const dialog = (open: boolean) => (
    <CloudSessionContext.Provider value={cloud as unknown as CloudSessionContextValue}>
      <PhoneLinkDialog open={open} onOpenChange={vi.fn()} onJoined={onJoined} />
    </CloudSessionContext.Provider>
  );
  const view = render(dialog(true));
  return { cloud, onJoined, close: () => view.rerender(dialog(false)) };
}

const code = () => screen.queryByRole("img", { name: "Code for your phone" });
/** Holds of the window's protection taken and not let go of. */
const held = () => core.protectWindow.mock.calls.reduce((holds, [protect]) => holds + (protect ? 1 : -1), 0);

describe("adding a phone", () => {
  beforeEach(() => core.protectWindow.mockClear());

  it("shows protected code on click", async () => {
    // The window stays out of screenshots while the code shows.
    const { cloud } = renderDialog(() => ({ state: "waiting" }));
    expect(code()).toBeNull();
    expect(cloud.openLink).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(code()).not.toBeNull());
    expect(code()?.querySelector("path")?.getAttribute("d")).toBe(
      "M0 0h1v1h-1zM2 0h1v1h-1zM1 1h1v1h-1zM0 2h1v1h-1zM2 2h1v1h-1z",
    );
    await waitFor(() => expect(cloud.linkStatus).toHaveBeenCalled());
    expect(held()).toBe(1);
  });

  it("protects window before code paints", async () => {
    let protect = () => {};
    core.protectWindow.mockImplementationOnce(() => new Promise((resolve) => (protect = () => resolve(true))));
    renderDialog(() => ({ state: "waiting" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(core.protectWindow).toHaveBeenCalledWith(true));
    expect(code()).toBeNull();
    await act(async () => protect());
    expect(code()).not.toBeNull();
  });

  it("early close lifts protection", async () => {
    // The dialog closes before the code shows.
    let protect = () => {};
    core.protectWindow.mockImplementationOnce(() => new Promise((resolve) => (protect = () => resolve(true))));
    const { close } = renderDialog(() => ({ state: "waiting" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(core.protectWindow).toHaveBeenCalledWith(true));
    close();
    await act(async () => protect());
    expect(held()).toBe(0);
  });

  it("hides the code when unprotected", async () => {
    core.protectWindow.mockResolvedValueOnce(false);
    renderDialog(() => ({ state: "waiting" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    const hidden = await screen.findByRole("alert");
    expect(hidden.textContent).toContain("so the code stays hidden");
    expect(code()).toBeNull();
    fireEvent.click(screen.getByRole("button", { name: "Show anyway" }));
    expect(code()).not.toBeNull();
    expect(held()).toBe(1);
  });

  it("ends link opened after close", async () => {
    let opened = () => {};
    const { cloud, close } = renderDialog(() => ({ state: "waiting" }));
    cloud.openLink.mockImplementationOnce(() => new Promise((resolve) => (opened = () => resolve(OPENED))));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(cloud.openLink).toHaveBeenCalled());
    close();
    await act(async () => opened());
    expect(cloud.closeLink).toHaveBeenCalledOnce();
    expect(core.protectWindow).not.toHaveBeenCalled();
  });

  it("lets phone in after digits", async () => {
    // The player compares the digits first, and the code hides meanwhile.
    const { cloud, onJoined } = renderDialog((approved) => (approved ? { state: "joined", name: "Pixel 9" } : ASKING));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));

    expect(await screen.findByText("Digits 4 8 2 9 1 5")).toBeTruthy();
    expect(screen.getByText("Let Pixel 9 in?")).toBeTruthy();
    expect(code()).toBeNull();
    await waitFor(() => expect(held()).toBe(0));
    expect(cloud.approveLink).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Let it in" }));
    expect(await screen.findByText("Pixel 9 joined")).toBeTruthy();
    expect(cloud.approveLink).toHaveBeenCalledOnce();
    expect(onJoined).toHaveBeenCalledOnce();
    expect(cloud.closeLink).not.toHaveBeenCalled();
  });

  it("flags an unproven phone", async () => {
    renderDialog(() => ({ ...ASKING, unproven: true }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("Let the phone that says it is Pixel 9 in?")).toBeTruthy();
    expect(screen.getByText(/could not prove/)).toBeTruthy();
  });

  it("never steps back from letting in", async () => {
    // The core answers from before the player's click a while longer.
    const { cloud } = renderDialog(() => ASKING);
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    fireEvent.click(await screen.findByRole("button", { name: "Let it in" }));
    expect(await screen.findByText("Letting Pixel 9 in")).toBeTruthy();
    const asked = cloud.linkStatus.mock.calls.length;
    await waitFor(() => expect(cloud.linkStatus.mock.calls.length).toBeGreaterThan(asked + 1));
    expect(screen.getByText("Letting Pixel 9 in")).toBeTruthy();
    expect(screen.queryByRole("button", { name: "Let it in" })).toBeNull();
    expect(cloud.approveLink).toHaveBeenCalledOnce();
  });

  it("refusal or close ends link", async () => {
    // The player turns the phone away or closes the dialog.
    const asking = renderDialog(() => ASKING);
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    fireEvent.click(await screen.findByRole("button", { name: "Turn it away" }));
    await waitFor(() => expect(asking.cloud.closeLink).toHaveBeenCalledOnce());
    expect(asking.cloud.approveLink).not.toHaveBeenCalled();

    asking.close();
    const waiting = renderDialog(() => ({ state: "waiting" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    await waitFor(() => expect(code()).not.toBeNull());
    waiting.close();
    await waitFor(() => expect(waiting.cloud.closeLink).toHaveBeenCalledOnce());
    expect(held()).toBe(0);
  });

  it("says why link ended", async () => {
    // A new code then opens a new link.
    const { cloud } = renderDialog(() => ({ state: "ended", reason: "second_phone" }));
    fireEvent.click(screen.getByRole("button", { name: "Show the code" }));
    expect(await screen.findByText("A second phone used the code, so it no longer works.")).toBeTruthy();
    expect(code()).toBeNull();

    fireEvent.click(screen.getByRole("button", { name: "Show a new code" }));
    await waitFor(() => expect(cloud.openLink).toHaveBeenCalledTimes(2));
    expect(cloud.closeLink).not.toHaveBeenCalled();
  });
});
