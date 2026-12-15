// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { Routes, Route, Navigate } from "react-router";
import { AppLayout } from "@/features/shell/AppLayout";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { ROUTES } from "@/features/shell/pages";
import { usePaintReport } from "@/lib/window-paint";

export function App() {
  const { enabled: cloudEnabled } = useCloudSession();
  // Once the shell painted, so the window shows with it.
  usePaintReport();
  return (
    <Routes>
      <Route element={<AppLayout />}>
        <Route index element={<Navigate to="/home" replace />} />
        {ROUTES.map(({ path, element, cloud }) => (
          <Route
            key={path}
            path={path}
            element={cloud && !cloudEnabled ? <Navigate to="/settings#cloud-backup" replace /> : element}
          />
        ))}
      </Route>
    </Routes>
  );
}

