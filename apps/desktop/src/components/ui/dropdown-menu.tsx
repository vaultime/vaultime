// SPDX-FileCopyrightText: 2023 shadcn
// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: MIT

import * as React from "react"
import { Menu as MenuPrimitive } from "@base-ui/react/menu"

import { useBackCloses } from "@/lib/back-layers"
import { cn } from "@/lib/utils"

/** A menu, which Android's back closes as well. */
function DropdownMenu({ actionsRef, onOpenChange, ...props }: MenuPrimitive.Root.Props) {
  const own = React.useRef<MenuPrimitive.Root.Actions>(null)
  const actions = actionsRef ?? own
  const [shown, setShown] = React.useState(props.defaultOpen ?? false)
  useBackCloses(props.open ?? shown, () => actions.current?.close())
  return (
    <MenuPrimitive.Root
      data-slot="dropdown-menu"
      actionsRef={actions}
      onOpenChange={(open, details) => {
        setShown(open)
        onOpenChange?.(open, details)
      }}
      {...props}
    />
  )
}

function DropdownMenuTrigger({ ...props }: MenuPrimitive.Trigger.Props) {
  return <MenuPrimitive.Trigger data-slot="dropdown-menu-trigger" {...props} />
}

function DropdownMenuContent({
  align = "start",
  alignOffset = 0,
  side = "bottom",
  sideOffset = 4,
  className,
  ...props
}: MenuPrimitive.Popup.Props &
  Pick<
    MenuPrimitive.Positioner.Props,
    "align" | "alignOffset" | "side" | "sideOffset"
  >) {
  return (
    <MenuPrimitive.Portal>
      {/* Fixed, as a menu left past the window's edge for the frame before
          it moves, as when a phone turns or its text grows, would make the
          page wider, and a phone zoomed out to fit it while the menu stayed. */}
      <MenuPrimitive.Positioner
        className="isolate z-50 outline-none"
        positionMethod="fixed"
        align={align}
        alignOffset={alignOffset}
        side={side}
        sideOffset={sideOffset}
      >
        <MenuPrimitive.Popup
          data-slot="dropdown-menu-content"
          className={cn(
            "z-50 max-h-(--available-height) w-max max-w-(--available-width) min-w-[max(var(--anchor-width),calc(8rem*var(--body-growth)))] origin-(--transform-origin) overflow-x-hidden overflow-y-auto rounded-xl border border-hairline bg-surface p-1 text-text shadow-lg shadow-scrim/40 duration-100 outline-none data-[side=bottom]:slide-in-from-top-2 data-[side=inline-end]:slide-in-from-left-2 data-[side=inline-start]:slide-in-from-right-2 data-[side=left]:slide-in-from-right-2 data-[side=right]:slide-in-from-left-2 data-[side=top]:slide-in-from-bottom-2 data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:overflow-hidden data-closed:fade-out-0 data-closed:zoom-out-95",
            className
          )}
          {...props}
        />
      </MenuPrimitive.Positioner>
    </MenuPrimitive.Portal>
  )
}

function DropdownMenuItem({
  className,
  variant = "default",
  ...props
}: MenuPrimitive.Item.Props & {
  variant?: "default" | "destructive"
}) {
  return (
    <MenuPrimitive.Item
      data-slot="dropdown-menu-item"
      data-variant={variant}
      className={cn(
        "relative flex cursor-default items-center gap-2 rounded-md px-2 py-1.5 text-sm pointer-coarse:min-h-12 text-soft outline-hidden select-none focus:bg-raised focus:text-text data-[variant=destructive]:text-destructive data-[variant=destructive]:focus:bg-destructive/10 data-disabled:pointer-events-none data-disabled:opacity-50 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
        className
      )}
      {...props}
    />
  )
}

export {
  DropdownMenu,
  DropdownMenuContent,
  DropdownMenuItem,
  DropdownMenuTrigger,
}
