// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState } from "react";
import { Undo2 } from "lucide-react";
import { Notice, PageRow, PageSection } from "@/components/layout/Page";
import { PathText } from "@/components/layout/PathText";
import { Button } from "@/components/ui/button";
import * as api from "@/lib/tauri";
import type { IgnoredProgram } from "@/lib/types";
import { cn, describeError } from "@/lib/utils";

/**
 * Programs the player said are no game, each with a way back. Hidden while
 * there are none, but for a list that failed, which says so here.
 */
export function IgnoredSection() {
  const [programs, setPrograms] = useState<IgnoredProgram[]>([]);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    let cancelled = false;
    api
      .listIgnoredPrograms()
      .then((next) => {
        if (!cancelled) setPrograms(next);
      })
      .catch((listError) => {
        if (!cancelled) setError(describeError(listError));
      });
    return () => {
      cancelled = true;
    };
  }, []);

  async function allow(program: IgnoredProgram) {
    setError(null);
    try {
      await api.allowProgram(program.path_key);
      setPrograms((current) => current.filter((entry) => entry.path_key !== program.path_key));
    } catch (allowError) {
      setError(describeError(allowError));
    }
  }

  if (programs.length === 0 && error === null) return null;
  return (
    <PageSection title="Ignored programs" description="Never tracked or offered as games.">
      {programs.map((program) => (
        <PageRow
          key={program.path_key}
          label={program.title}
          hint={<PathText path={program.path} className="text-fine" />}
        >
          <Button variant="outline" size="sm" onClick={() => void allow(program)}>
            <Undo2 className="size-3.5" />
            Allow again
            <span className="sr-only"> {program.title}</span>
          </Button>
        </PageRow>
      ))}
      {error && (
        <Notice tone="warning" className={cn(programs.length > 0 && "mt-4")}>
          {error}
        </Notice>
      )}
    </PageSection>
  );
}
