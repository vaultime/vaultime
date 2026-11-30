// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { act, fireEvent, screen } from "@testing-library/react";

// Steps through the page of the compact frame.

/** The page in front and its place in the history, as "/path?query at 2". */
export const where = () => screen.getByRole("status", { name: "Where" }).textContent;
export const press = (name: string) => act(() => void fireEvent.click(screen.getByRole("link", { name })));
export const pressButton = (name: string) => act(() => void fireEvent.click(screen.getByRole("button", { name })));
