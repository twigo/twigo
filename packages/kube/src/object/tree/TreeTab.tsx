import { lazy, Suspense } from "react";
import type { ObjectRef, Resource, Tree, UnreadHealth } from "@twigo/protocol";
import { cn, StatusDot } from "@twigo/ui";
import { ErrorMessage, useChanges, useClusterLine } from "@twigo/workbench";
import { NotRead } from "../../ViewStatus";
import { Coming } from "../Coming";
import { Branches } from "./Branches";
import { branchesOf, counted, treeShape } from "./model";
import { readOf } from "./read";
import type { TreeStates } from "./states";

// The canvas, with @xyflow/react and dagre, loads as a tree is first drawn on it.
const Canvas = lazy(() => import("./Canvas"));

/**
 * The tree of the open object, with what of it could not be read: a canvas in
 * the object's own tab, and branches in the details beside a list, which have
 * no room for one.
 */
export function TreeTab({
  as,
  tree,
  self,
  uri,
  states,
  resources,
  onOpen,
}: {
  as: "canvas" | "branches";
  tree: Tree;
  /** The open object. */
  self: ObjectRef;
  /** The editor's, which what the person folded and looked at is kept by. */
  uri: string;
  states: TreeStates;
  resources: readonly Resource[];
  onOpen: (target: ObjectRef) => void;
}) {
  useChanges(states.changes);
  const lined = useClusterLine();
  const { root } = tree;
  // Before the object has come nothing is known of its owners.
  if (root === "") return lined ? <NotRead /> : <Coming className="p-3" />;
  const folds = states.folds(uri, root);
  const shared = {
    root,
    label: `Tree of ${self.kind} ${self.name}`,
    resources,
    showsNamespace: self.namespace === null,
    onOpen,
    onFold: (id: string, folded: boolean) => {
      states.fold(uri, root, id, folded);
    },
  };
  const notes = { tree, kind: self.kind, resources };
  if (as === "branches")
    return (
      <div className="p-2">
        <Branches
          key={root}
          {...shared}
          branches={branchesOf(tree, self, folds)}
        />
        <Notes {...notes} className="px-2 pt-3" />
      </div>
    );
  return (
    <div className="relative h-full">
      <Suspense fallback={<Coming className="p-3" />}>
        <Canvas
          key={root}
          {...shared}
          shape={treeShape(tree, self, folds)}
          listed={tree.listed}
          kept={states.view(uri, root)}
          onLook={(view) => {
            states.look(uri, root, view);
          }}
        />
      </Suspense>
      <Notes
        {...notes}
        className="absolute bottom-2 left-2 max-h-1/2 max-w-[min(30rem,calc(100%-1rem))] overflow-auto rounded-lg bg-popover px-3 py-2 shadow-md"
      />
    </div>
  );
}

/** What neither view draws: what is still to come or could not be read. */
function Notes({
  tree,
  kind,
  resources,
  className,
}: {
  tree: Tree;
  /** The open object's. */
  kind: string;
  resources: readonly Resource[];
  className: string;
}) {
  const lined = useClusterLine();
  const { told, unread } = readOf(tree, lined);
  const untold = tree.health_unread;
  const none =
    !unread &&
    !tree.unsaid &&
    tree.owners.length + tree.owned.length + tree.unavailable.length === 0;
  if (!unread && !tree.unsaid && !none && told.length + untold.length === 0)
    return null;
  return (
    <div
      aria-live="polite"
      className={cn("flex flex-col gap-1 text-label", className)}
    >
      {none && (
        <p className="text-support">Nothing owns it, and it owns nothing.</p>
      )}
      {tree.unsaid && (
        <p className="text-support">
          Twigo cannot tell what this {kind} owns: no extension says.
        </p>
      )}
      {unread && (
        <p aria-busy={!lined} className="text-support">
          {lined ? "Not read yet." : "Reading what it owns…"}
        </p>
      )}
      {told.map(({ group, kind, error }) => (
        <p key={`${group}/${kind}`} className="text-error">
          {kind}: <ErrorMessage error={error} />
        </p>
      ))}
      {untold.map((of) => (
        <Untold key={`${of.group}/${of.kind}`} {...of} resources={resources} />
      ))}
    </div>
  );
}

/** A kind of which an extension's rule could not tell every object's health. */
function Untold({
  group,
  kind,
  unread: { rows, extension, message },
  resources,
}: UnreadHealth & { resources: readonly Resource[] }) {
  return (
    <p>
      <StatusDot tone="warn" className="mr-1.5 align-middle" />
      Health unknown for{" "}
      {counted(resources, { group, version: "", kind }, rows)}
      <span className="block text-support">
        {extension}: {message}
      </span>
    </p>
  );
}
