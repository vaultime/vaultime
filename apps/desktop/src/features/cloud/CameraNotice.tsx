// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { RefreshCw, Settings } from "lucide-react";
import { Notice } from "@/components/layout/Page";
import { Button } from "@/components/ui/button";
import { DEVICE } from "@/lib/platform";
import { openAppSettings } from "@/lib/tauri";
import { logFailure } from "@/lib/utils";
import type { CameraState } from "./scan";

/** What keeps the camera from scanning and what helps, or nothing while it starts or shows. */
function trouble(camera: CameraState): string | null {
  switch (camera) {
    case "refused":
      return "Vaultime may not use the camera. Allow it in Android's settings.";
    case "held":
      return "Another app uses the camera. Close it, then try again.";
    case "failed":
      return "The camera is busy or did not start. Close other apps that use it, then try again.";
    case "missing":
      return `This ${DEVICE} shows no camera Vaultime can use.`;
    default:
      return null;
  }
}

/** Why the camera does not scan, what helps and `instead`, the other way in. */
export function CameraNotice({ camera, retry, instead }: { camera: CameraState; retry: () => void; instead: string }) {
  const text = trouble(camera);
  if (!text) return null;
  return (
    <>
      <Notice tone="warning">
        {text}
        {camera === "refused" ? (
          <Button size="sm" onClick={() => void openAppSettings().catch(logFailure("opening Android's settings"))}>
            <Settings className="size-3.5" />
            Open settings
          </Button>
        ) : (
          camera !== "missing" && (
            <Button size="sm" onClick={retry}>
              <RefreshCw className="size-3.5" />
              Try again
            </Button>
          )
        )}
      </Notice>
      <p className="text-sm text-faint">{instead}</p>
    </>
  );
}
