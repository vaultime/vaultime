// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { cleanup, fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, describe, expect, it } from "vitest";
import { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } from "./dropdown-menu";

describe("DropdownMenu", () => {
  afterEach(cleanup);

  it("keeps a menu fixed", async () => {
    render(
      <DropdownMenu>
        <DropdownMenuTrigger>Sort</DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem>Last played</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Sort" }));
    const positioner = (await screen.findByRole("menu")).parentElement!;
    // Placed once it shows, as before that it waits at the window's corner.
    await waitFor(() => expect(positioner.style.opacity).not.toBe("0"));
    expect(positioner.style.position).toBe("fixed");
  });
});
