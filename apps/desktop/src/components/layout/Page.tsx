// SPDX-FileCopyrightText: 2026 Dominik Schwimmbeck
// SPDX-License-Identifier: GPL-3.0-or-later

// Building blocks for pages that read like a document: a header, sections
// with their title on the left, and rows separated by hairlines.

import type { ReactNode, Ref } from "react";
import { cn } from "@/lib/utils";
import { anchorOf } from "@/lib/anchors";

/**
 * The head of a page. The steps stand at the right edge beside the title, or
 * in a line of their own under it where the longest title and they do not
 * fit, and the sentence always goes under both. So they stay under the
 * pointer from week to week, whatever the title, the sentence and the other
 * controls say. Those stand before the steps where there is room for all,
 * else under the sentence.
 */
export function PageHeader({
  overline,
  title,
  aside,
  steps,
  headingRef,
  children,
}: {
  overline: ReactNode;
  title: string;
  /** Controls that may come and go, like a button that shares the year. */
  aside?: ReactNode;
  /** Controls that keep their place, like week arrows. */
  steps?: ReactNode;
  /** The title, for a page that moves the focus to it when what had it goes. */
  headingRef?: Ref<HTMLHeadingElement>;
  /** The sentence under the title. */
  children?: ReactNode;
}) {
  return (
    <header className="@container border-b border-rule px-(--gutter) pt-4 pb-7">
      <div className="flex flex-wrap items-end gap-x-6 gap-y-2.5">
        {/* As wide as the longest title at least, and it takes all the room the steps leave. */}
        <div className="min-w-0 flex-[1000_1_calc(250px*var(--display-growth))]">
          <div className="label-small">{overline}</div>
          <h1
            ref={headingRef}
            // Takes the focus from the page alone, never from Tab.
            tabIndex={headingRef ? -1 : undefined}
            className="font-display mt-1.5 text-title leading-[1.1] outline-none"
          >
            {title}
          </h1>
        </div>
        {aside && <div className="order-3 flex min-w-0 flex-wrap gap-2.5 @min-[54em]:order-none">{aside}</div>}
        {steps && (
          // Wraps only at a phone's largest text, where no line holds them.
          <div className="order-1 flex min-w-0 flex-auto flex-wrap items-center justify-between gap-2.5 @min-[54em]:order-none">
            {steps}
          </div>
        )}
        {children && (
          <p
            className={cn(
              "order-2 basis-full font-prose text-lead leading-[1.45] text-pretty text-soft",
              // Room for two lines, so the page under it stays in place from week to week.
              steps && "min-h-[2.9em]",
            )}
          >
            <span className="block max-w-[calc(640px*var(--body-growth))]">{children}</span>
          </p>
        )}
      </div>
    </header>
  );
}

export function PageSection({
  title,
  description,
  wide = false,
  children,
}: {
  title: string;
  description?: ReactNode;
  /** Content that needs room, like a year of days. It sits beside the title only when the section is wide. */
  wide?: boolean;
  children: ReactNode;
}) {
  return (
    <section id={anchorOf(title)} className="@container scroll-mt-6 border-b border-rule py-9">
      <div
        className={cn(
          "grid gap-x-12 gap-y-4",
          wide ? "@min-[1100px]:grid-cols-[260px_minmax(0,1fr)]" : "lg:grid-cols-[260px_minmax(0,1fr)]",
        )}
      >
        <div>
          <h2 className="font-display text-lg leading-tight">{title}</h2>
          {description && (
            <p className="mt-2 max-w-[60ch] text-sm leading-relaxed text-pretty text-faint">{description}</p>
          )}
        </div>
        <div className="min-w-0">{children}</div>
      </div>
    </section>
  );
}

/** A label with an optional hint on the left and a value or control on the right. */
export function PageRow({
  label,
  hint,
  htmlFor,
  field = false,
  children,
}: {
  label: ReactNode;
  hint?: ReactNode;
  /** Id of the control, so the label focuses it. */
  htmlFor?: string;
  /** Holds a text field, which goes under the label in a row under 28em and fills the line with `@max-[28em]:w-full`. */
  field?: boolean;
  children?: ReactNode;
}) {
  const Label = htmlFor ? "label" : "div";
  return (
    // The control goes under the label once beside it the label would get narrower than its basis.
    // In a grid, as in a dialog, the row narrows past that basis too.
    <div
      className={cn(
        "flex min-w-0 flex-wrap items-center justify-between gap-x-8 gap-y-3 border-b border-rule py-4 first:pt-0 last:border-b-0",
        field && "@container",
      )}
    >
      <div className="min-w-0 flex-1 basis-[calc(150px*var(--body-growth))]">
        <Label htmlFor={htmlFor} className="text-row text-text">
          {label}
        </Label>
        {hint && <p className="mt-1 max-w-[calc(520px*var(--body-growth))] text-ui leading-relaxed text-faint">{hint}</p>}
      </div>
      {/* A long word breaks where no line could hold it, as a cipher's name at a phone's largest text. */}
      {children !== undefined && (
        <div className={cn("ml-auto max-w-full shrink-0 text-right [overflow-wrap:anywhere]", field && "@max-[28em]:w-full")}>
          {children}
        </div>
      )}
    </div>
  );
}

/** A square button that steps through weeks, months or years in a page header, or a value up and down. */
export function StepButton({
  label,
  disabled,
  onClick,
  className,
  children,
  ref,
}: {
  label: string;
  disabled: boolean;
  onClick: () => void;
  className?: string;
  children: ReactNode;
  ref?: Ref<HTMLButtonElement>;
}) {
  return (
    <button
      ref={ref}
      type="button"
      aria-label={label}
      title={label}
      // Turned off, it stays focusable, so the keyboard keeps its place at the last step.
      aria-disabled={disabled || undefined}
      onClick={disabled ? undefined : onClick}
      className={cn(
        "flex size-[34px] shrink-0 items-center justify-center rounded-lg bg-glint/7 text-soft ring-1 ring-glint/8 transition-colors ring-inset hover:bg-glint/11 hover:text-text focus-visible:ring-2 focus-visible:ring-accent/60 focus-visible:outline-none aria-disabled:pointer-events-none aria-disabled:bg-transparent aria-disabled:text-faint/50",
        className,
      )}
    >
      {children}
    </button>
  );
}

/** A one-line message under a header or inside a section. */
export function Notice({
  tone = "info",
  children,
  className,
}: {
  tone?: "info" | "warning";
  children: ReactNode;
  className?: string;
}) {
  return (
    <div
      role={tone === "warning" ? "alert" : "status"}
      // A path in a message, which has no spaces, breaks where it must instead of running past the page.
      className={cn(
        "flex flex-wrap items-center justify-between gap-3 border-l-2 py-1.5 pl-4 text-sm [overflow-wrap:anywhere]",
        tone === "warning" ? "border-amber text-amber" : "border-accent text-soft",
        className,
      )}
    >
      {children}
    </div>
  );
}
