import { useEffect, useId, useState, type ReactNode } from "react";
import type { LineMark, PlanChange } from "@twigo/protocol";
import { Button, Callout, cn, Skeleton } from "@twigo/ui";
import { ErrorCode } from "../ErrorMessage";
import type { ActionSheet } from "./sheet";
import { canUnlock, UNLOCK } from "./unlock";

/** How long an answer may take before the dialog draws that it waits. */
const SLOW_MS = 300;
/** How many of several objects show their lines open. */
const OPEN = 3;
/** How deep a line's own indent still sets where it goes on, in characters: the box keeps room for its text. */
const DEEPEST = 24;

const SIGN: Readonly<Record<LineMark, string>> = {
  added: "+",
  removed: "-",
  kept: " ",
};

const TINT: Readonly<Record<LineMark, string>> = {
  added: "bg-ok/14",
  removed: "bg-error/12",
  kept: "text-quiet",
};

function useSlow(waiting: boolean): boolean {
  const [slow, setSlow] = useState(false);
  useEffect(() => {
    if (!waiting) return;
    const timer = setTimeout(() => {
      setSlow(true);
    }, SLOW_MS);
    return () => {
      clearTimeout(timer);
      setSlow(false);
    };
  }, [waiting]);
  return slow;
}

/**
 * What the action would write for the values on screen, or why it would write
 * nothing. While an answer is on its way the last one stays, dimmed.
 */
export function Writes({ sheet }: { sheet: ActionSheet }) {
  const { form, plan, refusal, pending } = sheet;
  const slow = useSlow(pending);
  const stale = (children: ReactNode) => (
    <div aria-busy={pending} className={cn("min-w-0", pending && "opacity-50")}>
      {children}
    </div>
  );
  if (refusal) {
    const { blocked } = refusal;
    return stale(
      <div role="alert">
        <Callout tone="error" title={refusal.message}>
          <ErrorCode error={refusal} />
          <div className="flex gap-2">
            {blocked && canUnlock(blocked) && (
              <Button
                type="button"
                size="sm"
                variant="outline"
                onClick={() => {
                  void sheet.unlock();
                }}
              >
                {UNLOCK}
              </Button>
            )}
            <Button
              type="button"
              size="sm"
              variant="outline"
              onClick={() => {
                sheet.retry();
              }}
            >
              Try Again
            </Button>
          </div>
        </Callout>
      </div>,
    );
  }
  const faults = form?.refused != null ? [form.refused] : (form?.faults ?? []);
  if (faults.length > 0) {
    return stale(
      <div role="alert" className="grid gap-1.5">
        {faults.map((fault) => (
          <Callout key={fault} tone="error" title={fault} />
        ))}
      </div>,
    );
  }
  if (plan?.dryRun) {
    return stale(
      <Changes changes={plan.dryRun.changes} warnings={plan.dryRun.warnings} />,
    );
  }
  if (form && !form.ready) {
    return (
      <p className="text-support">
        What it would write shows once the form is filled in.
      </p>
    );
  }
  return (
    slow && (
      <div
        role="status"
        aria-label="Asking what it would write"
        className="grid gap-1.5"
      >
        <Skeleton className="h-3 w-32" />
        <Skeleton className="h-24" />
      </div>
    )
  );
}

/** `web-…` for a name the server ends itself. */
const nameOf = ({ object: { name } }: PlanChange) =>
  /[-.]$/.test(name) ? `${name}…` : name;

function heading(changes: readonly PlanChange[]): string {
  const [first, ...more] = changes;
  if (!first) return "Writes nothing";
  const verb = changes.every(({ creates }) => creates)
    ? "Creates"
    : "Writes to";
  return more.length === 0
    ? `${verb} ${first.object.kind} ${nameOf(first)}`
    : `${verb} ${changes.length.toLocaleString("en")} objects`;
}

function Changes({
  changes,
  warnings,
}: {
  changes: readonly PlanChange[];
  warnings: readonly string[];
}) {
  const title = useId();
  const count = changes
    .flatMap(({ lines }) => lines)
    .filter(({ mark }) => mark !== "kept").length;
  return (
    <section aria-labelledby={title} className="grid min-w-0 gap-1">
      <h3
        id={title}
        className="text-2xs font-semibold text-support wrap-anywhere"
      >
        {heading(changes)}{" "}
        <span className="font-normal tabular-nums text-quiet">
          {count === 1 ? "1 line" : `${count.toLocaleString("en")} lines`}
        </span>
      </h3>
      <div
        tabIndex={0}
        role="group"
        aria-labelledby={title}
        className="max-h-[min(330px,30vh)] scroll-shade overflow-x-hidden overflow-y-auto rounded-lg bg-editor py-1 [--scroll-surface:var(--editor)] shadow-[inset_0_0_0_1px_var(--border)] outline-none focus-visible:shadow-[inset_var(--focus-ring)]"
      >
        {changes.length === 1
          ? changes.map((change) => <Lines key="only" change={change} />)
          : changes.map((change, at) => (
              <details
                key={`${change.object.namespace ?? ""}/${change.object.name}/${String(at)}`}
                open={at < OPEN}
                className="group"
              >
                <summary className="cursor-pointer px-2 py-0.5 text-xs outline-none hover:bg-row-hover focus-visible:shadow-[inset_var(--focus-ring)]">
                  <span className="font-semibold">
                    {change.object.kind} {nameOf(change)}
                  </span>{" "}
                  {change.object.namespace !== null && (
                    <span className="text-support">
                      {change.object.namespace}
                    </span>
                  )}
                </summary>
                <Lines change={change} />
              </details>
            ))}
      </div>
      {warnings.length > 0 && (
        <Callout tone="warn" title="The server warns">
          <ul className="list-disc pl-4">
            {warnings.map((warning) => (
              <li key={warning}>{warning}</li>
            ))}
          </ul>
        </Callout>
      )}
    </section>
  );
}

/**
 * A change's lines, whose sign says what colour says too. A line too long for
 * the box goes on under its own text, past the sign, so it does not read as two.
 */
function Lines({ change }: { change: PlanChange }) {
  return (
    <div className="font-mono text-2xs leading-[18px]">
      {change.lines.map(({ mark, text }, at) => {
        const indent = Math.min(text.search(/[^ ]|$/), DEEPEST);
        const hang = `${String(2 + indent)}ch`;
        return (
          <div
            key={at}
            data-mark={mark}
            className={cn(
              "pr-2 wrap-anywhere whitespace-pre-wrap select-text",
              TINT[mark],
            )}
            style={{
              paddingLeft: `calc(0.5rem + ${hang})`,
              textIndent: `-${hang}`,
            }}
          >
            {`${SIGN[mark]} ${text}`}
          </div>
        );
      })}
    </div>
  );
}
