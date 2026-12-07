import { toIpcError, type History, type Revision } from "@twigo/protocol";
import { notify } from "@twigo/ui";
import { humanDuration } from "@twigo/utils";
import {
  spaceMark,
  type QuickPickItem,
  type Workbench,
} from "@twigo/workbench";
import { singularTitle } from "../kinds";
import { diffUri, objectUri, type ObjectInput } from "../uri";
import { workloadOf } from "./workload";

function itemOf(revision: Revision, now: number): QuickPickItem {
  const what = revision.restart
    ? "Restart"
    : revision.images.join(", ") || "no images";
  const age = humanDuration(now - Date.parse(revision.created));
  return {
    id: revision.name,
    label: `${revision.number > 0 ? String(revision.number) : "–"}  ${what}`,
    description: [revision.cause, age].filter(Boolean).join(" · "),
    ...(revision.current && {
      disabled: true,
      state: { tone: "ok" as const, label: "Current" },
    }),
  };
}

/** The revision kubectl calls the previous one: the second highest number the workload lists. */
function previousOf(history: History): Revision | undefined {
  return [...history.revisions].sort((a, b) => b.number - a.number)[1];
}

/**
 * What Roll Back… does (ARCHITECTURE 4.3): lists the workload's revisions
 * newest first, the one it runs disabled and the cursor on the previous one,
 * and opens the rollback's diff tab for the one chosen.
 */
export async function pickRollback(
  workbench: Workbench,
  object: ObjectInput,
  kind: string,
): Promise<void> {
  const { backend, editors, quickAccess, spaces } = workbench;
  const editor = objectUri(object);
  const workload = workloadOf(editor);
  if (!workload) return;
  const history = await backend.invoke("revisions_get", workload);
  if (history.problem) throw toIpcError(history.problem);
  const what = `${singularTitle(kind)} ${object.name}`;
  const previous = previousOf(history);
  if (!history.revisions.some(({ current }) => !current)) {
    notify.info(`${what} has no other revision to roll back to`, {
      tile: spaceMark(spaces.get(object.space)),
    });
    return;
  }
  const now = Date.now();
  const picked = await quickAccess.pick(
    `Roll back ${what} to revision`,
    history.revisions.map((revision) => itemOf(revision, now)),
    previous?.name,
  );
  if (picked)
    editors.open(diffUri({ kind: "rollback", editor, revision: picked.id }));
}
