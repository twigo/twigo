import type { ReactNode } from "react";
import { ChevronDown, ChevronRight } from "lucide-react";
import { cn } from "../lib/cn";

/**
 * A titled part of a view that folds, such as Overview's sections. The chevron
 * leads, the title is strong over a hairline and a hover shows on the chevron;
 * the summary at the header's end is cut before the title is, and chevron,
 * title and summary are one toggle. A section holding what is wrong marks its
 * header with a 3 px edge in its tone, as a problem row of a list is marked,
 * and the header of the section in view sticks to the top of the part that
 * scrolls, over its own content, which is isolated so that nothing in it, a
 * list's sticky header as well, paints over the header or takes its clicks.
 * The header holds the section's actions at its end.
 */
export function Section({
  title,
  open,
  onToggle,
  summary,
  tone,
  actions,
  id,
  className,
  children,
}: {
  title: string;
  open: boolean;
  /** `all` while Alt is held, as the toggle of every section of the page. */
  onToggle: (all: boolean) => void;
  summary?: ReactNode;
  tone?: "error" | "warn" | undefined;
  actions?: ReactNode;
  /** What finds the section in the page, such as the place a scroll keeps. */
  id?: string;
  className?: string;
  children: ReactNode;
}) {
  const Chevron = open ? ChevronDown : ChevronRight;
  return (
    <section
      aria-label={title}
      data-section={id}
      className={cn("flex flex-col gap-2", className)}
    >
      <div
        data-tone={tone}
        className={cn(
          "sticky top-0 z-10 shrink-0 bg-editor px-3.5",
          tone && "shadow-[inset_3px_0_0_var(--edge)]",
        )}
      >
        <div className="flex h-6 items-center gap-1 border-b border-border-subtle">
          <button
            type="button"
            aria-expanded={open}
            onClick={(event) => {
              onToggle(event.altKey);
            }}
            className="group/title flex h-full min-w-0 flex-1 items-center gap-1 text-left text-body font-semibold text-strong outline-none focus-visible:shadow-[var(--focus-ring)]"
          >
            <Chevron
              aria-hidden
              className="size-3 shrink-0 text-support group-hover/title:text-content"
            />
            <span className="max-w-full shrink-0 truncate">{title}</span>
            {summary && (
              <span className="ml-auto min-w-0 truncate pl-2 text-xs font-normal text-support">
                {summary}
              </span>
            )}
          </button>
          {actions}
        </div>
      </div>
      {open && <div className="isolate px-3.5">{children}</div>}
    </section>
  );
}
