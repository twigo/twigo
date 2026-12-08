import {
  accessOfSpace,
  parseAddress,
  unchangeable,
  type ContextKeyDescriptor,
  type ContextKeys,
  type ContextValue,
  type Lookup,
  type Workbench,
} from "@twigo/workbench";
import { WorkingCopies } from "./copies";
import {
  MANIFEST_KIND,
  OBJECT_KIND,
  parseDiffUri,
  parseDraftUri,
  parseManifestUri,
  parseObjectUri,
} from "../uri";
import { DraftEdits } from "./drafts";
import { Rollbacks } from "../rollout/rollbacks";
import { Previews } from "./previews";
import { Schemas } from "./schemas";

export interface EditServices {
  readonly copies: WorkingCopies;
  readonly drafts: DraftEdits;
  readonly schemas: Schemas;
  readonly previews: Previews;
  readonly rollbacks: Rollbacks;
  /** Whether the space's context is read-only by an admin's policy file, which nothing in Twigo lifts. */
  lockedByPolicy(space: string): boolean;
}

export function createEdits(workbench: Workbench): EditServices {
  const copies = new WorkingCopies(
    workbench.state,
    workbench.editors,
    workbench.buffers,
    workbench.spaces,
  );
  const rollbacks = new Rollbacks(workbench.backend);
  workbench.editors.onClose((uri) => {
    copies.closed(uri);
    rollbacks.closed(uri);
  });
  const drafts = new DraftEdits(workbench.backend, copies, workbench.editors);
  return {
    copies,
    drafts,
    schemas: new Schemas(workbench.backend),
    previews: new Previews(workbench.backend),
    rollbacks,
    lockedByPolicy: (id) => {
      const space = workbench.spaces.list.find(
        (candidate) => candidate.id === id,
      );
      const access = space && accessOfSpace(workbench.catalog, space);
      return access?.mode === "read-only" && unchangeable(access.source);
    },
  };
}

export type EditKeys = Pick<
  EditServices,
  "copies" | "drafts" | "previews" | "lockedByPolicy"
>;

/**
 * What holds of an editor's edit, as context keys: the `when` of the
 * commands that act on it. The workbench sets them for its active editor,
 * and a bar looks its own editor's up.
 */
export function editKeys(
  { copies, drafts, previews, lockedByPolicy }: EditKeys,
  uri: string,
): Readonly<Record<string, ContextValue>> {
  const proposal = drafts.proposal(uri);
  const ended = proposal?.ended === true;
  // An ended draft keeps its text to be read, and holds no edit that can go or be applied.
  const copy = ended ? undefined : copies.get(uri);
  const preview = previews.get(uri);
  const answer = preview?.state === "answered" ? preview.answer : undefined;
  const refused =
    preview?.state === "answered" && lockedByPolicy(preview.subject.space);
  const planning = preview?.state === "answered" && preview.planning;
  return {
    "edit.object": parseAddress(uri)?.kind === OBJECT_KIND,
    "edit.draft": proposal !== undefined && !proposal.ended,
    "edit.new": parseAddress(uri)?.kind === MANIFEST_KIND,
    "edit.dirty": copy !== undefined,
    // The text differs from what the editor opened with, the live object or the agent's text.
    "edit.edited": copy !== undefined && copy.text !== proposal?.text,
    "edit.based": copy?.base !== undefined,
    "edit.answered": answer !== undefined,
    "edit.conflicts": answer?.state === "conflicts",
    "edit.keepable": answer?.state !== "stale" || answer.keepable,
    "edit.ready": answer?.state === "ready",
    // A ready diff that no tab was opened for, because its editor was not shown when it came.
    "edit.unshown":
      answer?.state === "ready" && preview?.state === "answered"
        ? !preview.shown
        : false,
    // Where no unlock can lift the lock, the plan could only fail.
    "edit.policyLocked": refused,
    // A ready diff that was shown, of the text as it is now: its plan sends exactly that, and the engine plans a preview once.
    "edit.applicable":
      answer?.state === "ready" &&
      preview?.state === "answered" &&
      preview.shown &&
      preview.subject.text === copy?.text &&
      !planning &&
      !refused,
    "edit.recreate":
      answer?.state === "immutable" &&
      answer.recreate !== null &&
      !ended &&
      !planning &&
      !refused,
  };
}

/** The space an editor belongs to: an object's, a new manifest's and a draft's URI name it. */
export function editorSpace(uri: string): string | undefined {
  return (parseObjectUri(uri) ?? parseManifestUri(uri) ?? parseDraftUri(uri))
    ?.space;
}

/**
 * The editor whose edit an editor is about: a diff of an apply or of the
 * server's object is of the editor it follows, anything else is its own.
 */
export function sourceOf(uri: string): string {
  const diff = parseDiffUri(uri);
  return diff?.kind === "apply" || diff?.kind === "server" ? diff.editor : uri;
}

export const EDIT_KEYS: readonly ContextKeyDescriptor[] = [
  { key: "edit.object", description: "The editor is an object's." },
  { key: "edit.draft", description: "The editor is an agent's draft." },
  { key: "edit.new", description: "The editor is a new manifest." },
  { key: "edit.dirty", description: "The editor holds an edit." },
  {
    key: "edit.edited",
    description: "The text differs from what the editor opened with.",
  },
  { key: "edit.based", description: "The edit has a base to compare against." },
  {
    key: "edit.answered",
    description: "The core has answered the edit's preview.",
  },
  {
    key: "edit.conflicts",
    description: "The edit conflicts with the live object.",
  },
  {
    key: "edit.keepable",
    description: "The edit can stay while its base is stale.",
  },
  { key: "edit.ready", description: "The edit's preview is ready." },
  { key: "edit.unshown", description: "A ready preview has no tab yet." },
  {
    key: "edit.policyLocked",
    description: "The policy locks the edit, and no unlock lifts it.",
  },
  { key: "edit.applicable", description: "The shown preview can be applied." },
  {
    key: "edit.recreate",
    description: "The edit can apply by recreating the object.",
  },
];

export function editLookup(
  keys: ContextKeys,
  edits: EditKeys,
  uri: string,
): Lookup {
  return keys.overlay(keys.lookup(null), editKeys(edits, uri));
}
