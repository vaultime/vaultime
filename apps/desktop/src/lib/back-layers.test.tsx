// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, cleanup, fireEvent, render, renderHook, screen, waitFor } from "@testing-library/react";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

type Handler = (event: { canGoBack: boolean }) => void;

let handlers: Handler[] = [];
const unregister = vi.fn(async () => {});
let refuse = false;
/** Registrations the core has not answered yet, while `hold` is set. */
let hold = false;
const waiting: { answer: () => void; refuse: () => void }[] = [];

function listener(handler: Handler) {
  handlers.push(handler);
  return {
    unregister: async () => {
      handlers = handlers.filter((each) => each !== handler);
      await unregister();
    },
  };
}

vi.mock("./platform", () => ({
  PHONE: true,
  onBackButtonPress: vi.fn(async (handler: Handler) => {
    if (refuse) throw new Error("the core is busy");
    if (hold) {
      return new Promise<ReturnType<typeof listener>>((resolve, reject) =>
        waiting.push({ answer: () => resolve(listener(handler)), refuse: () => reject(new Error("the core is busy")) }),
      );
    }
    return listener(handler);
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

  it("closes newest layer first", async () => {
    // Once no layer is open, back goes to Android again.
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

  it("closed layer registers nothing", async () => {
    // Back stays with Android while nothing is open.
    const close = vi.fn();
    renderHook(() => useBackCloses(false, close));
    await settle();
    expect(handlers).toHaveLength(0);
    expect(close).not.toHaveBeenCalled();
  });

  it("calls close of latest render", async () => {
    // The layer renders again with a new close before back comes.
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

  it("closes dialog through its owner", async () => {
    // The owner holds the dialog open through its open prop.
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

  it("closes menu with own state", async () => {
    // The menu opens and closes by its own state, with no owner.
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

  it("retries after core refused", async () => {
    // The next layer asks for back again after the core refused the first.
    refuse = true;
    const first = renderHook(() => useBackCloses(true, () => {}));
    await settle();
    expect(handlers).toHaveLength(0);
    first.unmount();
    await settle();
    refuse = false;
    const close = vi.fn();
    const next = renderHook(() => useBackCloses(true, close));
    await settle();
    back();
    expect(close).toHaveBeenCalledOnce();
    next.unmount();
    await settle();
  });

  it("late refusal keeps newer registration", async () => {
    // An older registration is refused only after a newer one began.
    hold = true;
    const first = renderHook(() => useBackCloses(true, () => {}));
    first.unmount();
    const close = vi.fn();
    const next = renderHook(() => useBackCloses(true, close));
    hold = false;
    await act(async () => {
      waiting[0].refuse();
      waiting[1].answer();
    });
    await settle();
    back();
    expect(close).toHaveBeenCalledOnce();
    next.unmount();
    await settle();
    expect(handlers).toHaveLength(0);
    waiting.length = 0;
  });

  it("goes back after last close", async () => {
    // Back comes once the last layer closed but before Android heard of it.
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
