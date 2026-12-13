// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { render, screen } from "@testing-library/react";
import type { ContextType } from "react";
import { afterEach, describe, expect, it, vi } from "vitest";
import { LibraryContext } from "@/features/library/library-context";
import type { Device, SharedPlay } from "@/lib/types";
import { SharedPlayLines } from "./SharedPlay";

function device(id: string, name: string | null): Device {
  return {
    id,
    platform: "windows",
    app_version: "0.8.0",
    key_id: null,
    registered_at: "2026-01-01T00:00:00Z",
    name,
    merged_at: null,
  };
}

const DEVICES = [device("desktop", "Desktop"), device("laptop", "Kim's laptop"), device("deck", "Deck")];

function lines(sharedPlay: SharedPlay[]) {
  const library = { devices: DEVICES, sharedPlay } as unknown as NonNullable<ContextType<typeof LibraryContext>>;
  return render(
    <LibraryContext.Provider value={library}>
      <SharedPlayLines />
    </LibraryContext.Provider>,
  );
}

describe("the shared play lines", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("names how far play reaches", () => {
    // Each line says up to when the play of its device is here.
    vi.useFakeTimers({ now: new Date(2026, 11, 11, 20, 0) });
    lines([
      { device_id: "laptop", made_at: new Date(2026, 11, 11, 16, 0).toISOString() },
      { device_id: "deck", made_at: new Date(2026, 11, 8, 23, 40).toISOString() },
    ]);
    const shown = screen.getAllByText(/^Play from/).map((line) => line.textContent);
    expect(shown).toEqual(["Play from Deck up to Tue 23:40.", "Play from Kim's laptop up to 16:00."]);
    expect(screen.getByText("16:00").className).toBe("font-mono");
  });

  it("names the day further away", () => {
    vi.useFakeTimers({ now: new Date(2026, 11, 11, 20, 0) });
    lines([{ device_id: "laptop", made_at: new Date(2025, 9, 3, 16, 0).toISOString() }]);
    expect(screen.getByText(/^Play from/).textContent).toBe("Play from Kim's laptop up to 3 Oct 2025.");
  });

  it("skips devices without a backup", () => {
    const { container } = lines([]);
    expect(container.textContent).toBe("");
  });

  it("names unknown device by id", () => {
    vi.useFakeTimers({ now: new Date(2026, 11, 11, 20, 0) });
    lines([{ device_id: "phone-1", made_at: new Date(2026, 11, 11, 19, 5).toISOString() }]);
    expect(screen.getByText(/^Play from/).textContent).toBe("Play from phone-1 up to 19:05.");
  });
});
