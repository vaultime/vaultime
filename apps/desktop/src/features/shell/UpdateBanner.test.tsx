// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import { MemoryRouter } from "react-router";
import { describe, expect, it, vi } from "vitest";
import { UpdateContext, type UpdateState } from "@/features/updates/update-context";
import { UpdateBanner } from "./UpdateBanner";

/** The banner as of `state` on the page at `path`, with a rerender to a later one. */
function renderBanner(state: Partial<UpdateState>, path = "/") {
  const banner = (next: Partial<UpdateState>) => {
    const value: UpdateState = {
      status: "available",
      version: "0.9.0",
      step: null,
      error: null,
      checkedAt: null,
      managedBy: null,
      check: vi.fn(async () => {}),
      install: vi.fn(async () => {}),
      ...next,
    };
    return (
      <MemoryRouter initialEntries={[path]}>
        <UpdateContext.Provider value={value}>
          <UpdateBanner />
        </UpdateContext.Provider>
      </MemoryRouter>
    );
  };
  const view = render(banner(state));
  return { rerender: (next: Partial<UpdateState>) => view.rerender(banner(next)) };
}

describe("the update banner", () => {
  it("keeps focus while installing", () => {
    const { rerender } = renderBanner({});
    const button = screen.getByRole("button", { name: "Update and restart" });
    button.focus();
    rerender({ status: "installing" });
    expect(document.activeElement).toBe(button);
    expect(button.getAttribute("aria-disabled")).toBe("true");
    expect(button.textContent).toBe("Installing");
  });

  it("says the restart did not come", () => {
    const { rerender } = renderBanner({ status: "installing" });
    rerender({ status: "installed" });
    expect(screen.getByRole("status").textContent).toBe(
      "Vaultime v0.9.0 is installed. Quit Vaultime and open it again to run it.",
    );
    expect(screen.queryByRole("button", { name: /Update and restart|Installing/ })).toBeNull();
  });

  it("says a failed install at once", () => {
    const { rerender } = renderBanner({ status: "installing" });
    const alert = screen.getByRole("alert");
    rerender({ status: "failed", error: "The download broke off" });
    expect(screen.getByRole("alert")).toBe(alert);
    expect(alert.textContent).toBe("The update failed: The download broke off");
  });

  it("leaves the words to Settings", () => {
    // The Updates row there says the same, and a screen reader would hear it twice.
    const { rerender } = renderBanner({ status: "installing" }, "/settings");
    rerender({ status: "failed", error: "The download broke off" });
    expect(screen.getByText("The update failed: The download broke off")).toBeTruthy();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(screen.queryByRole("status")).toBeNull();
  });
});
