// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

/** The first address a pairing's QR code names, as `ip:port`. */
export function firstAddressOf(text: string): string | null {
  try {
    return new URL(text).searchParams.get("a")?.split(",")[0] || null;
  } catch {
    return null;
  }
}
