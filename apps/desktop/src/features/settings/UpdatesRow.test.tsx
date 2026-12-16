// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen } from "@testing-library/react";
import { beforeEach, describe, expect, it, vi } from "vitest";
import { UpdateContext, type UpdateState } from "@/features/updates/update-context";
import { openUrl } from "@/lib/platform";
import * as api from "@/lib/tauri";
import { UpdatesRow } from "./UpdatesRow";

vi.mock("@tauri-apps/plugin-log", () => ({ warn: vi.fn(async () => {}) }));
vi.mock("@tauri-apps/plugin-opener", () => ({ openUrl: vi.fn(async () => {}) }));
vi.mock("@/lib/tauri", () => ({ newerRelease: vi.fn(async (): Promise<string | null> => null) }));

/** The row as of `state`, with a rerender to a later one. */
function renderRow(state: Partial<UpdateState>) {
  const row = (next: Partial<UpdateState>) => {
    const value: UpdateState = {
      status: "current",
      version: null,
      step: null,
      error: null,
      checkedAt: null,
      managedBy: null,
      check: vi.fn(async () => {}),
      install: vi.fn(async () => {}),
      ...next,
    };
    return (
      <UpdateContext.Provider value={value}>
        <UpdatesRow />
      </UpdateContext.Provider>
    );
  };
  const view = render(row(state));
  return { rerender: (next: Partial<UpdateState>) => view.rerender(row(next)) };
}

describe("UpdatesRow", () => {
  beforeEach(() => vi.mocked(api.newerRelease).mockClear());

  it("says the website did not answer", async () => {
    vi.mocked(api.newerRelease).mockRejectedValueOnce(new Error("The website did not answer"));
    renderRow({ managedBy: "the AUR" });
    expect(
      await screen.findByText(
        "Updates come through the AUR. Vaultime could not ask the website for a newer version: The website did not answer",
      ),
    ).toBeTruthy();
  });

  it("offers check without asking website", () => {
    // Check now runs the updater, and the row asks the website nothing.
    renderRow({});
    expect(screen.getByRole("button", { name: "Check now" })).toBeTruthy();
    expect(api.newerRelease).not.toHaveBeenCalled();
  });

  it("shows download progress", () => {
    renderRow({ status: "installing", version: "0.9.0", step: { step: "downloading", percent: 42 } });
    expect(screen.getByText("Downloading version 0.9.0, 42 %. Vaultime restarts when it is done.")).toBeTruthy();
  });

  it("says download progress in steps", () => {
    // A screen reader hears the share move, every tenth and not every percent.
    renderRow({ status: "installing", version: "0.9.0", step: { step: "downloading", percent: 42 } });
    expect(screen.getByRole("status").textContent).toContain("Downloading version 0.9.0, 40 %.");
    expect(screen.getByText(/, 42 %\./).getAttribute("aria-hidden")).toBe("true");
  });

  it("says each step once", () => {
    // The spoken copy keeps its node from the step on, or the step is said again as a new node.
    const { rerender } = renderRow({ status: "installing", version: "0.9.0", step: { step: "downloading", percent: 10 } });
    const spoken = screen.getByText(/, 10 %\./, { ignore: '[aria-hidden="true"]' });
    rerender({ status: "installing", version: "0.9.0", step: { step: "downloading", percent: 11 } });
    expect(screen.getByText(/, 10 %\./, { ignore: '[aria-hidden="true"]' })).toBe(spoken);
  });

  it("says each hint as it changes", () => {
    // The row's words, from a check to an answer, stand in a live region.
    renderRow({ status: "checking" });
    expect(screen.getByRole("status").textContent).toBe("Looking for a new version.");
  });

  it("downloads without known size", () => {
    // The server names no size.
    renderRow({ status: "installing", version: "0.9.0", step: { step: "downloading", percent: null } });
    expect(screen.getByRole("status").textContent).toContain("Downloading version 0.9.0. Vaultime restarts when it is done.");
  });

  it("installs once downloaded", () => {
    // The download is in.
    renderRow({ status: "installing", version: "0.9.0", step: { step: "installing" } });
    expect(screen.getByRole("status").textContent).toContain("Installing version 0.9.0. Vaultime restarts when it is done.");
    expect(screen.getByRole("button", { name: "Update and restart" })).toHaveProperty("disabled", true);
  });

  it("names package manager only", async () => {
    // Updates come through it, so the row offers nothing to click.
    renderRow({ status: "managed", managedBy: "the AUR" });
    expect(screen.getByText("Updates come through the AUR.")).toBeTruthy();
    await vi.waitFor(() => expect(api.newerRelease).toHaveBeenCalledOnce());
    expect(screen.queryByRole("button")).toBeNull();
  });

  it("links download of newer version", async () => {
    // The website offers a newer version than this one.
    vi.mocked(api.newerRelease).mockResolvedValueOnce("0.9.0");
    renderRow({ status: "managed", managedBy: "a new download from the website" });
    fireEvent.click(await screen.findByRole("button", { name: "Download page" }));
    expect(screen.getByText("Version 0.9.0 is out. It installs over this one.")).toBeTruthy();
    expect(openUrl).toHaveBeenCalledWith("https://vaultime.org/#download");
  });

  it("unanswered website changes nothing", async () => {
    // An offline answer leaves the row as it was.
    vi.mocked(api.newerRelease).mockRejectedValueOnce({ kind: "offline", message: "no answer" });
    renderRow({ status: "managed", managedBy: "a new download from the website" });
    await vi.waitFor(() => expect(api.newerRelease).toHaveBeenCalledOnce());
    expect(screen.getByText("Updates come through a new download from the website.")).toBeTruthy();
    expect(screen.queryByRole("button")).toBeNull();
  });
});
