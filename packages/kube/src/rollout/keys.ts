import type { ContextValue, Lookup } from "@twigo/workbench";
import type { EditServices } from "../edit/services";
import { parseDiffUri } from "../uri";
import { workloadOf } from "./workload";

export type RolloutServices = Pick<
  EditServices,
  "rollbacks" | "lockedByPolicy"
>;

export const ROLLOUT_KEYS: readonly string[] = [
  "rollout.ready",
  "rollout.policyLocked",
  "rollout.applicable",
];

/**
 * What holds of a rollback tab, as context keys: the `when` of Roll Back.
 * The workbench sets them for its active editor, and the tab's bar looks its
 * own up.
 */
export function rolloutKeys(
  { rollbacks, lockedByPolicy }: RolloutServices,
  uri: string,
): Readonly<Record<string, ContextValue>> {
  const diff = parseDiffUri(uri);
  const workload =
    diff?.kind === "rollback" ? workloadOf(diff.editor) : undefined;
  const preview = rollbacks.get(uri);
  const ready =
    preview?.state === "answered" && preview.answer.state === "ready";
  const locked = workload !== undefined && lockedByPolicy(workload.space);
  return {
    "rollout.ready": ready,
    // Where no unlock can lift the lock, the plan could only fail.
    "rollout.policyLocked": ready && locked,
    // A ready preview whose plan does not run: the engine plans a preview once.
    "rollout.applicable": ready && !locked && !preview.planning,
  };
}

export function rolloutLookup(
  edits: RolloutServices,
  uri: string,
  base: Lookup,
): Lookup {
  const keys = rolloutKeys(edits, uri);
  return (key) => (key in keys ? keys[key] : base(key));
}

/** The context keys of a History view's marks, which its commands read. */
export const ROLLOUT_PAGE = "rollout.page";
export const ROLLOUT_MARKED = "rollout.marked";
export const ROLLOUT_PAIR = "rollout.pair";
/** Of the row a menu is built for: it is the revision the workload runs. */
export const ROLLOUT_CURRENT = "rollout.current";
/** Of the row a menu is built for: the workload lists an older revision. */
export const ROLLOUT_OLDER = "rollout.older";

/**
 * The keys of the `held` revisions marked in the History view that a page or
 * an inspector shows, for the scope of the whole page or inspector: Escape
 * clears them from anywhere in it while the History view is the one shown.
 */
export function markKeys(
  owner: string,
  held: number,
): Readonly<Record<string, ContextValue>> {
  return {
    [ROLLOUT_PAGE]: owner,
    [ROLLOUT_MARKED]: held > 0,
    [ROLLOUT_PAIR]: held === 2,
  };
}
