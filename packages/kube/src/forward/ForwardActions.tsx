import { InlineActions, StatusLabel } from "@twigo/ui";
import { useChanges, useWorkbench, type EditorProps } from "@twigo/workbench";
import { parseForwardUri } from "../uri";
import { withForward } from "./keys";
import type { Forwards } from "./service";
import { stateOf } from "./words";

/**
 * What the group shows of the active forward tab at the right of its tab
 * strip (ARCHITECTURE 4.3): its state, and the actions of the `editor/title`
 * menu that its state offers.
 */
export function ForwardActions({
  uri,
  forwards,
}: EditorProps & { forwards: Forwards }) {
  const workbench = useWorkbench();
  useChanges(forwards.changes);
  useChanges(workbench.menus.changes);
  useChanges(workbench.keys.changes);
  const input = parseForwardUri(uri);
  const forward = input && forwards.find(input);
  if (!forward) return null;
  const { label, tone, pulse, hollow } = stateOf(forward);
  const lookup = withForward(workbench.keys, forward);
  return (
    <div className="flex items-center gap-2">
      <StatusLabel
        tone={tone}
        {...(pulse && { pulse })}
        {...(hollow && { hollow })}
        className="text-xs"
      >
        {label}
      </StatusLabel>
      <InlineActions
        actions={workbench.actions("editor/title", lookup).flat()}
      />
    </div>
  );
}

/**
 * What the group shows of the active Port forwards page at the right of its
 * tab strip: the actions of the `editor/title` menu that act on every forward.
 */
export function ForwardsViewActions() {
  const workbench = useWorkbench();
  useChanges(workbench.menus.changes);
  useChanges(workbench.keys.changes);
  const lookup = workbench.keys.overlay(workbench.keys.lookup(null), {
    "forwards.page": true,
  });
  return (
    <InlineActions actions={workbench.actions("editor/title", lookup).flat()} />
  );
}
