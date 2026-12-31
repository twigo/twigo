import type { ApprovalAnswer, ApprovalAsk, Environment } from "@twigo/protocol";
import {
  ConfirmDialog,
  PropertyList,
  type ConfirmChoice,
  type Property,
} from "@twigo/ui";
import { ErrorMessage } from "../ErrorMessage";
import { ContextBadge } from "../operations/ContextBadge";
import {
  environmentChoices,
  environmentLines,
} from "../operations/environmentChoices";
import { contextAccent } from "../spaces/colors";
import { useChanges, useReturnFocus, useWorkbench } from "../react";
import { ASK_GUARD_MS, describeAsk } from "./service";

const MONO = "font-mono text-2xs wrap-anywhere select-text";

/**
 * The dialog of the ask a process makes (ARCHITECTURE 6.4), one at a time
 * in the order they came and saying how many wait, in its context's colour
 * as a plan's dialog has it. Deny is what Escape does, and focus starts on
 * it, or on the typed name, so a stray Enter allows nothing. An ask waits
 * while a plan's confirmation or the question of what a context is, which a
 * command of the person's asks, is open, so it takes neither that dialog's
 * focus nor its Escape, and it shows once that dialog is gone. An ask of a
 * context nobody marked asks what it is, with the process and what it asked
 * to do, and answers its type, or Deny. It comes
 * unbidden, so a click outside it, meant for what lies behind, answers
 * nothing; a plan's confirmation, which the person opened, still cancels on
 * one.
 */
export function ApprovalHost() {
  const { approvals, operations } = useWorkbench();
  useChanges(approvals.changes);
  useChanges(operations.changes);
  const ask = operations.confirming ? undefined : approvals.current;
  const returnFocus = useReturnFocus(ask !== undefined);
  if (!ask) return null;
  return (
    <AskDialog
      key={ask.id}
      ask={ask}
      waiting={approvals.asks.length}
      onCloseAutoFocus={returnFocus}
    />
  );
}

function AskDialog({
  ask,
  waiting,
  onCloseAutoFocus,
}: {
  ask: ApprovalAsk;
  waiting: number;
  onCloseAutoFocus: (event: Event) => void;
}) {
  const { approvals, catalog, colors } = useWorkbench();
  useChanges(approvals.changes);
  useChanges(catalog.changes);
  useChanges(colors.changes);
  const { details, failure, answering } = approvals;

  const access = catalog.find(ask.context)?.access;
  const environment = access?.environment ?? null;
  const answer = (given: ApprovalAnswer) => (typed: string | undefined) => {
    void approvals.answer(ask.id, given, typed);
  };

  const mark = (environment: Environment) => {
    answer({ kind: "mark", environment })(undefined);
  };

  const minutes = ask.lastingMinutes;
  const choices: ConfirmChoice[] = [
    {
      label: ask.typed ? `Allow ${ask.verb}` : "Allow once",
      destructive: ask.typed,
      onSelect: answer({ kind: "once" }),
    },
    ...(minutes === null
      ? []
      : [
          {
            label: `Allow for ${String(minutes)} ${minutes === 1 ? "minute" : "minutes"}`,
            onSelect: answer({ kind: "lasting" }),
          },
        ]),
  ];

  const claims: Property[] = [
    ...(ask.command === null
      ? []
      : [
          {
            key: "command",
            label: "The client says it runs",
            value: <code className={MONO}>{ask.command}</code>,
          },
        ]),
    ...(ask.impersonate === null
      ? []
      : [
          {
            key: "as",
            label: "Acting as",
            value: <code className={MONO}>{ask.impersonate}</code>,
          },
        ]),
  ];

  return (
    <ConfirmDialog
      badge={
        <>
          <ContextBadge
            context={ask.context}
            environment={environment}
            mode={access?.mode ?? "read-write"}
            unmarked={ask.unmarked}
          />
          {waiting > 1 && (
            <span className="ml-auto text-support tabular-nums">
              1 of {waiting}
            </span>
          )}
        </>
      }
      {...(environment === "production" && {
        accent: contextAccent(colors.of(ask.context)),
      })}
      question={
        ask.unmarked
          ? `What is ${ask.context}?`
          : `Allow ${ask.process} to ${describeAsk(ask)}?`
      }
      consequences={
        ask.unmarked
          ? [
              `${ask.process} asks to ${describeAsk(ask)}, and nobody has said what ${ask.context} is. Its type sets how Twigo asks.`,
              ...environmentLines(),
            ]
          : []
      }
      {...(ask.typed && { typed: ask.context })}
      {...(failure !== undefined && {
        error: <ErrorMessage error={failure} />,
      })}
      {...(details?.wide(ask.detail) && { width: "wide" as const })}
      busy={answering}
      guardMs={ASK_GUARD_MS}
      outsideCancels={false}
      cancel="Deny"
      choices={ask.unmarked ? environmentChoices(mark) : choices}
      onCancel={() => {
        answer({ kind: "deny" })(undefined);
      }}
      onCloseAutoFocus={onCloseAutoFocus}
    >
      {claims.length > 0 && <PropertyList items={claims} />}
      {details && <details.component detail={ask.detail} />}
    </ConfirmDialog>
  );
}
