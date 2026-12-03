// SPDX-FileCopyrightText: 2023 shadcn
// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: MIT

import * as React from "react"
import { Dialog as DialogPrimitive } from "@base-ui/react/dialog"

import { useBackCloses } from "@/lib/back-layers"
import { cn } from "@/lib/utils"
import { Button } from "@/components/ui/button"
import { XIcon } from "lucide-react"

/** A dialog, which Android's back closes as well. */
function Dialog({ actionsRef, onOpenChange, ...props }: DialogPrimitive.Root.Props) {
  const own = React.useRef<DialogPrimitive.Root.Actions>(null)
  const actions = actionsRef ?? own
  const [shown, setShown] = React.useState(props.defaultOpen ?? false)
  useBackCloses(props.open ?? shown, () => actions.current?.close())
  return (
    <DialogPrimitive.Root
      data-slot="dialog"
      actionsRef={actions}
      onOpenChange={(open, details) => {
        setShown(open)
        onOpenChange?.(open, details)
      }}
      {...props}
    />
  )
}

function DialogPortal({ ...props }: DialogPrimitive.Portal.Props) {
  return <DialogPrimitive.Portal data-slot="dialog-portal" {...props} />
}

function DialogClose({ ...props }: DialogPrimitive.Close.Props) {
  return <DialogPrimitive.Close data-slot="dialog-close" {...props} />
}

function DialogOverlay({
  className,
  ...props
}: DialogPrimitive.Backdrop.Props) {
  return (
    <DialogPrimitive.Backdrop
      data-slot="dialog-overlay"
      className={cn(
        "fixed inset-0 isolate z-50 bg-ink/85 duration-100 data-open:animate-in data-open:fade-in-0 data-closed:animate-out data-closed:fade-out-0",
        className
      )}
      {...props}
    />
  )
}

/**
 * A dialog in the middle of the window. One whose content grows while it is
 * open, like a list a scan fills, sits near the top instead, so it grows
 * downward and its title stays where it was.
 */
function DialogContent({
  className,
  children,
  grows = false,
  closable = true,
  ...props
}: DialogPrimitive.Popup.Props & {
  grows?: boolean
  /** Without the close button, for a dialog that closes only from its own buttons. */
  closable?: boolean
}) {
  return (
    <DialogPortal>
      <DialogOverlay />
      <DialogPrimitive.Popup
        data-slot="dialog-content"
        className={cn(
          "fixed left-1/2 z-50 grid w-full max-w-[calc(100%-2rem)] -translate-x-1/2 grid-cols-[minmax(0,1fr)] gap-5 overflow-y-auto rounded-2xl border border-hairline bg-surface p-6 text-sm text-text duration-100 outline-none sm:max-w-md data-open:animate-in data-open:fade-in-0 data-open:zoom-in-95 data-closed:animate-out data-closed:fade-out-0 data-closed:zoom-out-95",
          grows ? "top-[8dvh] max-h-[84dvh]" : "top-1/2 max-h-[calc(100dvh-2rem)] -translate-y-1/2",
          className
        )}
        {...props}
      >
        {children}
        {closable && (
          <DialogPrimitive.Close
            data-slot="dialog-close"
            render={
              <Button
                variant="ghost"
                className="absolute top-3 right-3"
                size="icon-sm"
              />
            }
          >
            <XIcon />
            <span className="sr-only">Close</span>
          </DialogPrimitive.Close>
        )}
      </DialogPrimitive.Popup>
    </DialogPortal>
  )
}

function DialogHeader({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-header"
      className={cn("flex flex-col gap-2", className)}
      {...props}
    />
  )
}

function DialogFooter({ className, ...props }: React.ComponentProps<"div">) {
  return (
    <div
      data-slot="dialog-footer"
      className={cn(
        // Sticks to the foot of a dialog taller than the window, so its buttons stay in view.
        // A label too long for a narrow window at a large text size takes a second line.
        "sticky -bottom-6 z-10 -mx-6 -mb-6 flex flex-col-reverse gap-2 rounded-b-2xl border-t border-rule bg-surface px-6 py-4 sm:flex-row sm:justify-end",
        "*:data-[slot=button]:h-auto *:data-[slot=button]:min-h-[34px] *:data-[slot=button]:py-1.5 *:data-[slot=button]:whitespace-normal",
        className
      )}
      {...props}
    />
  )
}

function DialogTitle({ className, ...props }: DialogPrimitive.Title.Props) {
  return (
    <DialogPrimitive.Title
      data-slot="dialog-title"
      className={cn(
        "font-display text-xl leading-tight text-balance",
        className
      )}
      {...props}
    />
  )
}

function DialogDescription({
  className,
  ...props
}: DialogPrimitive.Description.Props) {
  return (
    <DialogPrimitive.Description
      data-slot="dialog-description"
      className={cn(
        "text-sm leading-relaxed text-faint *:[a]:underline *:[a]:underline-offset-3 *:[a]:hover:text-text",
        className
      )}
      {...props}
    />
  )
}

export {
  Dialog,
  DialogClose,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogHeader,
  DialogTitle,
}
