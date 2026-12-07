import { Rewind } from "lucide-react";
import * as v from "valibot";
import type { ContextValue, Workbench } from "@twigo/workbench";
import type { ListServices } from "../services";
import { parseDiffUri } from "../uri";
import { ROLLOUT_KEYS, rolloutKeys } from "./keys";
import { workloadOf } from "./workload";

const TAB = v.object({ uri: v.string() });

/**
 * The commands of rolling a workload back to a revision (ARCHITECTURE 4.3,
 * 5.1) and the menus that place them. Roll Back sits in the bar of a
 * rollback's tab and plans from what that tab showed, so that in a context
 * that does not ask again it runs at once with an undo.
 */
export function registerRollout(
  workbench: Workbench,
  { edits }: Pick<ListServices, "edits">,
): void {
  const { commands, menus, editors, operations, keys } = workbench;
  const { rollbacks } = edits;

  commands.register({
    id: "k8s.rollout.confirm",
    title: "Roll Back",
    category: "Rollout",
    icon: Rewind,
    enablement: "rollout.applicable",
    sends: "write",
    run: async (args) => {
      const tab = v.safeParse(TAB, args);
      const uri = tab.success ? tab.output.uri : editors.active;
      if (uri === undefined) return;
      const last = rollbacks.get(uri);
      const diff = parseDiffUri(uri);
      const workload = diff?.kind === "rollback" && workloadOf(diff.editor);
      if (
        !workload ||
        last?.state !== "answered" ||
        last.answer.state !== "ready" ||
        last.planning
      )
        return;
      const { answer } = last;
      rollbacks.planning(uri, answer, true);
      let outcome: Awaited<ReturnType<typeof operations.run>>;
      try {
        outcome = await operations.run(
          { action: "rollback", space: workload.space, preview: answer.id },
          { icon: Rewind },
        );
      } finally {
        rollbacks.planning(uri, answer, false);
      }
      // A plan takes the preview whatever comes of it, so only a refusal, which takes nothing, leaves the tab as it was.
      if (outcome.state !== "refused") editors.close(uri);
    },
  });
  menus.append("rollout/diff", {
    command: "k8s.rollout.confirm",
    group: "navigation",
    when: "rollout.ready && !rollout.policyLocked",
  });
  menus.append("commandPalette", {
    command: "k8s.rollout.confirm",
    when: "rollout.applicable",
  });

  const follow = () => {
    const active = editors.active;
    const now: Readonly<Record<string, ContextValue>> =
      active === undefined ? {} : rolloutKeys(edits, active);
    for (const key of ROLLOUT_KEYS) keys.set(key, now[key]);
  };
  editors.changes.subscribe(follow);
  rollbacks.changes.subscribe(follow);
  follow();
}
