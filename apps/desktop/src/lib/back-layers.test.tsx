// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (event: { canGoBack: boolean }) => void;

let handlers: Handler[] = [];
const unregister = vi.fn(async () => {});

vi.mock("./platform", () => ({
  PHONE: true,
  onBackButtonPress: vi.fn(async (handler: Handler) => {
    handlers.push(handler);
    return {
      unregister: async () => {
        handlers = handlers.filter((each) => each !== handler);
        await unregister();
      },
    };
  }),
}));

const { useBackCloses } = await import("./back-layers");
const { Dialog, DialogContent, DialogTitle } = await import("@/components/ui/dialog");
const { DropdownMenu, DropdownMenuContent, DropdownMenuItem, DropdownMenuTrigger } = await import("@/components/ui/dropdown-menu");

/** Lets the registrations and their removal settle, as they cross to the core. */
const settle = () => act(async () => {});
const back = (canGoBack = false) => act(() => handlers.forEach((handler) => handler({ canGoBack })));

describe("back on Android", () => {
  beforeEach(() => {
    handlers = [];
    unregister.mockClear();
  });
  afterEach(() => vi.restoreAllMocks());

  it("closes the layer opened last first and leaves back to Android once none is open", async () => {
    const closeMenu = vi.fn();
    const closeDialog = vi.fn();
    const dialog = renderHook(({ open }) => useBackCloses(open, closeDialog), { initialProps: { open: true } });
    const menu = renderHook(({ open }) => useBackCloses(open, closeMenu), { initialProps: { open: true } });
    await settle();
    expect(handlers).toHaveLength(1);

    back();
    expect(closeMenu).toHaveBeenCalledOnce();
    expect(closeDialog).not.toHaveBeenCalled();
    menu.rerender({ open: false });
    back();
    expect(closeDialog).toHaveBeenCalledOnce();

    dialog.rerender({ open: false });
    await settle();
    expect(handlers).toHaveLength(0);
    expect(unregister).toHaveBeenCalledOnce();
  });

  it("leaves a closed layer alone and takes back nowhere while nothing is open", async () => {
    const close = vi.fn();
    renderHook(() => useBackCloses(false, close));
    await settle();
    expect(handlers).toHaveLength(0);
    expect(close).not.toHaveBeenCalled();
  });

  it("calls the newest close of a layer that rendered again", async () => {
    const first = vi.fn();
    const second = vi.fn();
    const layer = renderHook(({ close }) => useBackCloses(true, close), { initialProps: { close: first } });
    layer.rerender({ close: second });
    await settle();
    back();
    expect(first).not.toHaveBeenCalled();
    expect(second).toHaveBeenCalledOnce();
    layer.unmount();
    await settle();
  });

  it("closes a dialog its owner keeps open, through its owner", async () => {
    const onOpenChange = vi.fn();
    render(
      <Dialog open onOpenChange={onOpenChange}>
        <DialogContent>
          <DialogTitle>Edit game</DialogTitle>
        </DialogContent>
      </Dialog>,
    );
    await settle();
    back();
    expect(onOpenChange).toHaveBeenCalledWith(false, expect.anything());
    cleanup();
    await settle();
  });

  it("closes a menu that keeps its own state", async () => {
    render(
      <DropdownMenu>
        <DropdownMenuTrigger>Game actions</DropdownMenuTrigger>
        <DropdownMenuContent>
          <DropdownMenuItem>Edit</DropdownMenuItem>
        </DropdownMenuContent>
      </DropdownMenu>,
    );
    fireEvent.click(screen.getByRole("button", { name: "Game actions" }));
    await settle();
    expect(screen.getByRole("menu")).toBeTruthy();
    back();
    await waitFor(() => expect(screen.queryByRole("menu")).toBeNull());
    await settle();
    expect(handlers).toHaveLength(0);
    cleanup();
  });

  it("goes back a page when back comes after the last layer closed but before Android heard", async () => {
    const goBack = vi.spyOn(window.history, "back").mockImplementation(() => {});
    const layer = renderHook(() => useBackCloses(true, () => {}));
    await settle();
    const [handler] = handlers;
    layer.unmount();
    act(() => handler({ canGoBack: true }));
    expect(goBack).toHaveBeenCalledOnce();
    await settle();
    act(() => handler({ canGoBack: false }));
    expect(goBack).toHaveBeenCalledOnce();
  });
});
