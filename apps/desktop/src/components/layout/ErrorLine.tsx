// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ReactNode } from "react";
import { cn } from "@/lib/utils";

/**
 * A line that says what went wrong. It breaks anywhere it must, as a path,
 * an address or a key in it has no spaces to break at.
 */
export function ErrorLine({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <p role="alert" className={cn("text-amber [overflow-wrap:anywhere]", className)}>
      {children}
    </p>
  );
}
