// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import type { ComponentProps } from "react";
import { onRadioKeys } from "@/lib/radio-group";

/**
 * A group of `role="radio"` buttons that the arrow keys, Home and End move
 * through, see `onRadioKeys`. Each radio takes the focus, so the group needs
 * none.
 */
export function RadioGroup(props: Omit<ComponentProps<"div">, "role" | "onKeyDown">) {
  // eslint-disable-next-line jsx-a11y-x/interactive-supports-focus -- the radios inside take the focus and their keys reach the group
  return <div role="radiogroup" onKeyDown={onRadioKeys} {...props} />;
}
