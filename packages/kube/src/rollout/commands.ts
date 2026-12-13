import { GitCompare, History, Rewind, X } from "lucide-react";
import * as v from "valibot";
import type { ContextValue, Lookup, Workbench } from "@twigo/workbench";
import type { LucideIcon } from "lucide-react";
import type { ListServices } from "../services";
import { PATCH } from "../resourceActions";
import { diffUri, objectUri, parseDiffUri, parseObjectUri } from "../uri";
import {
  ROLLOUT_CURRENT,
  ROLLOUT_KEYS,
  ROLLOUT_MARKED,
  ROLLOUT_OLDER,
  ROLLOUT_PAGE,
  ROLLOUT_PAIR,
  rolloutKeys,
} from "./keys";
import { revisionsOf, workloadOf } from "./workload";

const TAB = v.object({ uri: v.string() });
const REVISION = v.object({
  editor: v.string(),
  revision: v.string(),
  /** The revision older than it that the workload lists. */
  previous: v.optional(v.string()),
});
const PAIR = v.object({ editor: v.string(), from: v.string(), to: v.string() });

/**
 * The commands of rolling a workload back to a revision (ARCHITECTURE 4.3,
 * 5.1) and the menus that place them. Roll Back sits in the bar of a
 * rollback's tab and plans from what that tab showed, so that in a context
 * that does not ask again it runs at once with an undo.
 */
export function registerRollout(
  workbench: Workbench,
  { edits, marks }: Pick<ListServices, "edits" | "marks">,
): void {
  const { commands, menus, editors, operations, keys, keybindings } = workbench;
  const { rollbacks } = edits;
  keys.registry.register(ROLLOUT_KEYS);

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
      if (outcome.state === "done") editors.close(uri);
      // A plan that ends otherwise than done or refused may have taken the preview, and then the diff shown can no longer run, so the tab asks anew; where it took none, as when the question of what an unmarked context is was dismissed, asking again is harmless.
      else if (outcome.state !== "refused") rollbacks.again(uri);
    },
  });
  menus.append("rollout/diff", {
    command: "k8s.rollout.confirm",
    group: "navigation",
    when: "rollout.ready && !rollout.policyLocked",
  });

  const follow = () => {
    const active = editors.active;
    const now: Readonly<Record<string, ContextValue>> =
      active === undefined ? {} : rolloutKeys(edits, active);
    for (const { key } of ROLLOUT_KEYS) keys.set(key, now[key]);
  };
  editors.changes.subscribe(follow);
  rollbacks.changes.subscribe(follow);
  follow();

  const revision = <S extends typeof REVISION | typeof PAIR>(
    id: string,
    title: string,
    icon: LucideIcon,
    menu: "rollout/revision" | "rollout/marked",
    when: string | undefined,
    schema: S,
    run: (arg: v.InferOutput<S>) => void,
    requires?: ReturnType<typeof PATCH>,
  ) => {
    commands.register({
      id,
      title,
      category: "Rollout",
      icon,
      internal: true,
      ...(requires && { requires: [requires] }),
      run: (args) => {
        const parsed = v.safeParse(schema, args);
        if (parsed.success) run(parsed.output);
      },
    });
    menus.append(menu, {
      command: id,
      group: "navigation",
      ...(when && { when }),
    });
  };
  const rollBack = (editor: string, name: string) => {
    editors.open(diffUri({ kind: "rollback", editor, revision: name }));
  };
  const compare = (editor: string, from: string, to: string) => {
    editors.open(diffUri({ kind: "revisions", editor, from, to }));
  };
  revision(
    "k8s.rollout.revision.rollBack",
    "Roll Back to This Revision…",
    Rewind,
    "rollout/revision",
    `!${ROLLOUT_CURRENT}`,
    REVISION,
    ({ editor, revision: name }) => {
      rollBack(editor, name);
    },
    PATCH("You may not roll it back"),
  );
  revision(
    "k8s.rollout.revision.compareWithPrevious",
    "Compare with Previous",
    GitCompare,
    "rollout/revision",
    ROLLOUT_OLDER,
    REVISION,
    ({ editor, revision: name, previous }) => {
      if (previous !== undefined) compare(editor, previous, name);
    },
  );
  menus.append("rollout/changes", {
    command: "k8s.rollout.revision.compareWithPrevious",
    group: "navigation",
    order: 0,
  });
  menus.append("rollout/changes", {
    command: "k8s.resource.rollBack",
    group: "navigation",
    order: 1,
  });
  revision(
    "k8s.rollout.revision.open",
    "Open Revision",
    History,
    "rollout/revision",
    undefined,
    REVISION,
    ({ editor, revision: name }) => {
      const workload = parseObjectUri(editor);
      if (!workload) return;
      editors.open(
        objectUri({
          space: workload.space,
          gvr: {
            group: "apps",
            version: "v1",
            resource: revisionsOf(editor),
          },
          ...(workload.namespace !== undefined && {
            namespace: workload.namespace,
          }),
          name,
        }),
      );
    },
  );
  revision(
    "k8s.rollout.revisions.compare",
    "Compare",
    GitCompare,
    "rollout/marked",
    ROLLOUT_PAIR,
    PAIR,
    ({ editor, from, to }) => {
      compare(editor, from, to);
    },
  );

  commands.register({
    id: "k8s.rollout.revisions.clearMarks",
    title: "Clear Marks",
    category: "Rollout",
    icon: X,
    enablement: ROLLOUT_MARKED,
    run: (_args, lookup: Lookup) => {
      const editor = lookup(ROLLOUT_PAGE);
      if (typeof editor === "string") marks.clear(editor);
    },
  });
  menus.append("rollout/marked", {
    command: "k8s.rollout.revisions.clearMarks",
    group: "9_clear",
  });
  // Registered after k8s.details.close, so it takes Escape from it while a mark is held, in an inspector too.
  keybindings.register("core", [
    {
      key: "escape",
      command: "k8s.rollout.revisions.clearMarks",
      when: ROLLOUT_MARKED,
    },
  ]);
}
