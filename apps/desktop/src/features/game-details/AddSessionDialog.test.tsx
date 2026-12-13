// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { fireEvent, render, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  HOUR_MS,
  MANUAL_SESSION_DEFAULT_AGO_MS,
  MANUAL_SESSION_MAX_HOURS,
  MINUTE_MS,
  STEAM_LAUNCHER,
} from "@/lib/constants";
import * as api from "@/lib/tauri";
import { toLocalInput } from "@/lib/time";
import { AddSessionDialog } from "./AddSessionDialog";

vi.mock("@/lib/tauri", () => ({ addManualSession: vi.fn(async () => {}) }));

const NOW = new Date(2026, 10, 29, 21, 0);

function open(props: Partial<Parameters<typeof AddSessionDialog>[0]> = {}) {
  const onOpenChange = vi.fn();
  const onAdded = vi.fn();
  render(
    <AddSessionDialog
      gameId="game-1"
      gameTitle="Velvet Static"
      steamGame={false}
      open
      onOpenChange={onOpenChange}
      onAdded={onAdded}
      {...props}
    />,
  );
  return { onOpenChange, onAdded };
}

const type = (label: string, value: string) => fireEvent.change(screen.getByLabelText(label), { target: { value } });
const add = () => screen.getByRole("button", { name: /Add session|Save session/ });

describe("AddSessionDialog", () => {
  beforeEach(() => {
    vi.useFakeTimers({ now: NOW, toFake: ["Date"] });
    vi.mocked(api.addManualSession).mockClear();
  });
  afterEach(() => {
    vi.useRealTimers();
  });

  it("adds one hour by default", async () => {
    // The default hour ended a while before now.
    const { onOpenChange, onAdded } = open();
    expect(screen.getByText("Adds 1h 00m of active time.")).toBeTruthy();
    type("Where, optional", "On the Steam Deck");
    fireEvent.click(add());

    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    const start = new Date(NOW.getTime() - MANUAL_SESSION_DEFAULT_AGO_MS).toISOString();
    expect(api.addManualSession).toHaveBeenCalledWith("game-1", start, HOUR_MS, "On the Steam Deck", null);
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("takes decimal hours in whole milliseconds", async () => {
    const { onAdded } = open();
    type("Started at", toLocalInput(new Date(NOW.getTime() - 3 * HOUR_MS)));
    type("Hours", "1.5");
    type("Minutes", "1");
    expect(screen.getByText("Adds 1h 31m of active time.")).toBeTruthy();
    fireEvent.click(add());
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(vi.mocked(api.addManualSession).mock.calls[0][2]).toBe(1.5 * HOUR_MS + MINUTE_MS);
  });

  it("refuses impossible play", () => {
    // It refuses play that ends in the future, lasts nothing or runs too long.
    open();
    type("Started at", toLocalInput(new Date(NOW.getTime() - 30 * MINUTE_MS)));
    expect(screen.getByText("The session would end in the future.")).toBeTruthy();
    expect(add()).toHaveProperty("disabled", true);

    type("Started at", toLocalInput(new Date(NOW.getTime() - 100 * HOUR_MS)));
    type("Hours", "0");
    expect(screen.getByText("Say how long you played.")).toBeTruthy();
    expect(add()).toHaveProperty("disabled", true);
    type("Hours", String(MANUAL_SESSION_MAX_HOURS + 1));
    expect(add()).toHaveProperty("disabled", true);
  });

  it("marks play through Steam", async () => {
    const { onAdded } = open({ steamGame: true });
    fireEvent.click(screen.getByLabelText(/Played through Steam/));
    fireEvent.click(add());
    await waitFor(() => expect(onAdded).toHaveBeenCalled());
    expect(vi.mocked(api.addManualSession).mock.calls[0][4]).toBe(STEAM_LAUNCHER);
  });

  it("hides Steam for other games", () => {
    open();
    expect(screen.queryByLabelText(/Played through Steam/)).toBeNull();
  });

  it("fills timed play in minutes", () => {
    // The dialog can also set the timed play aside.
    const onDiscard = vi.fn();
    const timedFrom = new Date(NOW.getTime() - 95.5 * MINUTE_MS).toISOString();
    const { onOpenChange } = open({ timedFrom, onDiscard });
    expect(screen.getByText("Save the timed play")).toBeTruthy();
    expect(screen.getByLabelText("Hours")).toHaveProperty("value", "1");
    expect(screen.getByLabelText("Minutes")).toHaveProperty("value", "35");

    fireEvent.click(screen.getByRole("button", { name: "Discard" }));
    expect(onDiscard).toHaveBeenCalled();
    fireEvent.click(screen.getByRole("button", { name: "Keep timing" }));
    expect(onOpenChange).toHaveBeenCalledWith(false);
  });

  it("caps timer at longest session", () => {
    // The timer was left running past the longest session.
    const timedFrom = new Date(NOW.getTime() - (MANUAL_SESSION_MAX_HOURS + 5) * HOUR_MS).toISOString();
    open({ timedFrom });
    expect(screen.getByLabelText("Hours")).toHaveProperty("value", String(MANUAL_SESSION_MAX_HOURS));
    expect(screen.getByLabelText("Minutes")).toHaveProperty("value", "0");
  });

  it("stays open when saving fails", async () => {
    vi.mocked(api.addManualSession).mockRejectedValueOnce({ kind: "database", message: "Database is locked" });
    const { onOpenChange, onAdded } = open();
    fireEvent.click(add());
    expect(await screen.findByText(/Database is locked/)).toBeTruthy();
    expect(onAdded).not.toHaveBeenCalled();
    expect(onOpenChange).not.toHaveBeenCalledWith(false);
  });
});
