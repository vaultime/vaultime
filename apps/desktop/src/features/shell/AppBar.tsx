// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

import { useEffect, useState, type ReactNode, type RefObject } from "react";
import { Link, useLocation, useNavigate } from "react-router";
import { ArrowLeft, Search } from "lucide-react";
import { useCloudSession } from "@/features/cloud/cloud-context";
import { cn } from "@/lib/utils";
import { useHistoryPlace } from "./history";
import { PLACES } from "./places";
import { isTabRoot, parentOf } from "./tabs";

/**
 * The page's own title, once it scrolled up under the bar, so the bar names
 * the page only where the page no longer does.
 */
function useTitleUnderBar(scroller: RefObject<HTMLElement | null>, bar: RefObject<HTMLElement | null>, key: string) {
  const [title, setTitle] = useState<string | null>(null);
  useEffect(() => {
    const area = scroller.current;
    if (!area) return;
    let frame = 0;
    const check = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => {
        const heading = area.querySelector("h1");
        const edge = (bar.current ?? area).getBoundingClientRect().bottom;
        setTitle(heading && heading.getBoundingClientRect().bottom <= edge ? heading.textContent : null);
      });
    };
    check();
    area.addEventListener("scroll", check, { passive: true });
    return () => {
      cancelAnimationFrame(frame);
      area.removeEventListener("scroll", check);
    };
  }, [scroller, bar, key]);
  return title;
}

/**
 * The bar over each page of the compact shell: Up on a page opened from a
 * tab, the page's title once it scrolled away, search, and on the pages of
 * the tabs what the foot of the rail holds, Settings and Cloud.
 */
export function AppBar({
  scrolled,
  scroller,
  bar,
  onSearch,
}: {
  scrolled: boolean;
  scroller: RefObject<HTMLElement | null>;
  bar: RefObject<HTMLDivElement | null>;
  onSearch: () => void;
}) {
  const { pathname, key } = useLocation();
  const navigate = useNavigate();
  const { enabled: cloudEnabled } = useCloudSession();
  const root = isTabRoot(pathname);
  const title = useTitleUnderBar(scroller, bar, key);
  const hasHistory = useHistoryPlace() > 0;

  return (
    <div
      ref={bar}
      className={cn(
        "sticky top-0 z-20 flex h-(--top-bar) items-center gap-1 px-1 pt-[var(--inset-top,0px)] transition-colors",
        // Solid like the tab bar, as a see-through fill shows the page behind the title.
        scrolled && "bg-window",
      )}
    >
      {!root && (
        <BarButton
          label="Up"
          onClick={() => void (hasHistory ? navigate(-1) : navigate(parentOf(pathname), { replace: true }))}
        >
          <ArrowLeft className="size-5" strokeWidth={1.8} />
        </BarButton>
      )}
      {/* The page's own heading names it for a screen reader. */}
      <span
        aria-hidden
        className={cn(
          "min-w-0 flex-1 truncate font-display text-lg leading-tight transition-opacity",
          root ? "pl-3" : "pl-1",
          !title && "opacity-0",
        )}
      >
        {title}
      </span>
      <BarButton label="Search games, pages and settings" onClick={onSearch}>
        <Search className="size-5" strokeWidth={1.8} />
      </BarButton>
      {root &&
        PLACES.filter((each) => each.rail === "foot" && (cloudEnabled || !each.cloud)).map(
          ({ id, to, label, title: name, icon: Icon }) => (
            <Link
              key={id}
              to={to}
              aria-label={name ?? label}
              title={name ?? label}
              className="flex size-12 shrink-0 items-center justify-center rounded-full text-soft transition-colors hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
            >
              <Icon className="size-5" strokeWidth={1.8} />
            </Link>
          ),
        )}
    </div>
  );
}

function BarButton({ label, onClick, children }: { label: string; onClick: () => void; children: ReactNode }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className="flex size-12 shrink-0 items-center justify-center rounded-full text-soft transition-colors hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none"
    >
      {children}
    </button>
  );
}
