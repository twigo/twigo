import { useState } from "react";
import type { ObjectRef } from "@twigo/protocol";
import { ActionBar } from "@twigo/ui";
import { useChanges, useWorkbench } from "@twigo/workbench";

/**
 * What the page offers on a Deployment's newest revision: to compare it with
 * the one before it, through the command of a History row, and to roll back,
 * through the workload's own Roll Back… (ARCHITECTURE 4.3).
 */
export function RevisionActions({
  editor,
  current,
  previous,
}: {
  /** The Deployment's address, which the comparison's tab names. */
  editor: string;
  current: ObjectRef;
  previous: ObjectRef;
}) {
  const workbench = useWorkbench();
  useChanges(workbench.menus.changes);
  useChanges(workbench.commands.changes);
  useChanges(workbench.keys.changes);
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const actions = workbench.actions(
    "rollout/changes",
    workbench.keys.lookup(element),
    { editor, revision: current.name, previous: previous.name },
  );
  return (
    <div ref={setElement}>
      <ActionBar inline actions={actions} />
    </div>
  );
}
