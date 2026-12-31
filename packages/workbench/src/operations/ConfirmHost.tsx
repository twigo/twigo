import { ConfirmDialog } from "@twigo/ui";
import { useChanges, useReturnFocus, useWorkbench } from "../react";
import { ActionDialog } from "./ActionDialog";
import { contextProps, planProps } from "./confirmProps";
import { ContextBadge } from "./ContextBadge";
import { environmentChoices, environmentLines } from "./environmentChoices";

/**
 * The dialog of the plan the person is asked to confirm (ARCHITECTURE 6.4),
 * in its context's colour: the context's type and name first, a strip along
 * the top where the context is production, and neither for a plan on no
 * context. Where a command met a context nobody marked, the dialog that asks
 * what it is comes first. An extension's action has a dialog of its own, which
 * stands until one of the two covers it.
 */
export function ConfirmHost() {
  const { operations, colors } = useWorkbench();
  useChanges(operations.changes);
  useChanges(colors.changes);
  const { asking, marking, sheet } = operations;
  const returnFocus = useReturnFocus(
    asking !== undefined || marking !== undefined || sheet !== undefined,
  );
  if (!asking) {
    if (!marking) {
      return (
        sheet && (
          <ActionDialog
            key="action"
            sheet={sheet}
            onCloseAutoFocus={returnFocus}
          />
        )
      );
    }
    return (
      <ConfirmDialog
        key={marking.context}
        badge={
          <ContextBadge
            context={marking.context}
            environment={null}
            mode="guarded"
            unmarked
          />
        }
        question={`What is ${marking.context}?`}
        consequences={[
          "Nobody has said, so Twigo asks before a change or an exec on it. Its type sets how it asks.",
          ...environmentLines(),
        ]}
        choices={environmentChoices(marking.choose)}
        onCancel={marking.cancel}
        onCloseAutoFocus={returnFocus}
      />
    );
  }
  const { plan, look } = asking;
  const { context } = plan;
  return (
    <ConfirmDialog
      key={plan.id}
      {...(context !== null &&
        contextProps(colors, {
          context: context.name,
          environment: context.environment,
          mode: context.mode,
        }))}
      {...planProps(plan)}
      choices={[
        {
          label: plan.confirm,
          icon: look.icon,
          destructive: plan.destructive,
          onSelect: asking.confirm,
        },
      ]}
      onCancel={asking.cancel}
      onCloseAutoFocus={returnFocus}
    />
  );
}
