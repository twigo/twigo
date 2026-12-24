import { InlineActions, StatusLabel } from "@twigo/ui";
import { useChanges, useWorkbench } from "@twigo/workbench";
import type { SessionStatus } from "./terminal";
import { stateOf } from "./words";

/**
 * What the group shows of the active shell or debug tab at the right of its
 * tab strip (ARCHITECTURE 4.3): its state, and the actions of the
 * `editor/title` menu that it offers, Restart once it ended, which the key
 * `ended` says.
 */
export function SessionActions({
  uri,
  status,
  ended,
}: {
  uri: string;
  status: SessionStatus;
  ended: string;
}) {
  const workbench = useWorkbench();
  useChanges(workbench.menus.changes);
  useChanges(workbench.keys.changes);
  const lookup = workbench.keys.overlay(workbench.keys.lookup(null), {
    [ended]: status.state === "ended" || status.state === "restored",
  });
  const { label, tone, pulse } = stateOf(status);
  return (
    <div className="flex items-center gap-2">
      <StatusLabel tone={tone} {...(pulse && { pulse })} className="text-xs">
        {label}
      </StatusLabel>
      <InlineActions
        actions={workbench.actions("editor/title", lookup, { uri }).flat()}
      />
    </div>
  );
}
