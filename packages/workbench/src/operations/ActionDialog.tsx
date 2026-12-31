import { ConfirmDialog, cn } from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { contextAccent } from "../spaces/colors";
import { ActionFields } from "./ActionFields";
import { confirmLists } from "./confirmLists";
import { ContextBadge } from "./ContextBadge";
import type { ActionSheet } from "./sheet";
import { Writes } from "./Writes";

/**
 * The dialog of an extension's action (ARCHITECTURE 5.3): the form beside what
 * its values would write, then what follows from it and the name to type, all
 * of the one plan that its button runs.
 */
export function ActionDialog({
  sheet,
  onCloseAutoFocus,
}: {
  sheet: ActionSheet;
  onCloseAutoFocus: (event: Event) => void;
}) {
  const { spaces, catalog, colors } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(catalog.changes);
  useChanges(colors.changes);
  const { plan, form, action } = sheet;
  const context = spaces.get(sheet.asked.space)?.contexts[0];
  const access =
    context === undefined ? undefined : catalog.find(context)?.access;
  const inputs = form?.inputs ?? [];
  // Until the form comes its place is kept, so nothing moves as it does.
  const fields = form ? inputs.length > 0 : action.asks;
  return (
    <ConfirmDialog
      {...(context !== undefined &&
        access && {
          badge: (
            <ContextBadge
              context={context}
              environment={access.environment}
              mode={access.mode}
              unmarked={access.source.kind === "unmarked"}
            />
          ),
          ...(access.environment === "production" && {
            accent: contextAccent(colors.of(context)),
          }),
        })}
      question={plan?.question ?? form?.question ?? action.title}
      lead={
        <div
          className={cn(
            "grid min-w-0 items-start gap-5",
            fields &&
              "grid-cols-[minmax(0,1fr)_minmax(0,1.1fr)] max-[640px]:grid-cols-1",
          )}
        >
          {fields && (
            <ActionFields
              inputs={inputs}
              values={sheet.inputs}
              onSet={(name, value, typing) => {
                sheet.set(name, value, typing);
              }}
            />
          )}
          <Writes sheet={sheet} />
        </div>
      }
      consequences={plan?.consequences ?? []}
      lists={plan ? confirmLists(plan) : []}
      {...(plan?.commandLine != null && { command: plan.commandLine })}
      asked={plan?.id}
      {...(plan?.friction.kind === "typed" && { typed: plan.friction.text })}
      {...(action.asks && { width: "form" as const })}
      stale={sheet.pending && plan !== undefined}
      choices={[
        {
          label: plan?.confirm ?? action.title,
          icon: action.icon,
          ...(plan && { destructive: plan.destructive }),
          disabled: !sheet.confirmable,
          onSelect: (typed) => {
            sheet.confirm(typed);
          },
        },
      ]}
      onCancel={() => {
        sheet.cancel();
      }}
      onCloseAutoFocus={onCloseAutoFocus}
    />
  );
}
