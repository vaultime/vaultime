// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Eye } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";

/**
 * Stands in for a secret the window could not keep out of screenshots:
 * why it stays hidden, and a button that shows it anyway.
 */
export function HiddenSecret({ reason, onShow }: { reason: string; onShow: () => void }) {
  return (
    <Notice tone="warning">
      <span>{reason} Show it only while nobody records or shares your screen.</span>
      <Button variant="outline" size="sm" onClick={onShow}>
        <Eye className="size-3.5" />
        Show anyway
      </Button>
    </Notice>
  );
}
