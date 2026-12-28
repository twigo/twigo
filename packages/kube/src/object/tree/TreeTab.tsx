import { lazy, Suspense, useRef } from "react";
import { List, Network } from "lucide-react";
import type { ObjectRef, Resource, Tree, UnreadHealth } from "@twigo/protocol";
import { IconButton, StatusDot } from "@twigo/ui";
import { ErrorMessage, useChanges, useClusterLine } from "@twigo/workbench";
import { inWords } from "../../kinds";
import { NotRead } from "../../ViewStatus";
import { Coming } from "../Coming";
import { refResource } from "../useObject";
import { treeShape } from "./model";
import { readOf } from "./read";
import type { TreeStates } from "./states";
import { TreeList } from "./TreeList";

// The canvas, with @xyflow/react and dagre, loads as a tree is first drawn.
const Canvas = lazy(() => import("./Canvas"));

/**
 * The tree of the open object, as a canvas or as plain rows, one choice for
 * every object, with what of it could not be read.
 */
export function TreeTab({
  tree,
  self,
  uri,
  states,
  resources,
  onOpen,
}: {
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
  const clusterScoped = self.namespace === null;
  const as = states.as();
  const other = as === "tree" ? "list" : "tree";
  // Each view has the button in a place of its own, so the one that comes takes
  // the focus of the one that was pressed.
  const button = useRef<HTMLButtonElement>(null);
  const focused = useRef(false);
  const switcher = (
    <IconButton
      ref={(element) => {
        button.current = element;
        if (!element || !focused.current) return;
        focused.current = false;
        element.focus();
      }}
      icon={as === "tree" ? List : Network}
      label={`Show as ${other}`}
      onClick={() => {
        focused.current = document.activeElement === button.current;
        states.showAs(other);
      }}
    />
  );
  const untold = tree.health_unread.map((kind) => (
    <Untold
      key={`${kind.group}/${kind.kind}`}
      {...kind}
      resources={resources}
    />
  ));
  const unsaid = tree.unsaid ? (
    <p className="text-support">
      Twigo cannot tell what this {self.kind} owns: no extension says.
    </p>
  ) : undefined;
  // Before the object has come nothing is known of its owners.
  if (tree.root === "") return lined ? <NotRead /> : <Coming className="p-3" />;
  if (as === "list")
    return (
      <div className="relative p-3 text-body">
        <div className="absolute top-2.5 right-2.5">{switcher}</div>
        <TreeList
          tree={tree}
          clusterScoped={clusterScoped}
          unsaid={unsaid}
          notes={untold}
          onOpen={onOpen}
        />
      </div>
    );
  const { root } = tree;
  return (
    <div className="relative h-full">
      <Suspense fallback={<Coming className="p-3" />}>
        <Canvas
          key={root}
          shape={treeShape(tree, self, states.folds(uri, root))}
          root={root}
          label={`Tree of ${self.kind} ${self.name}`}
          resources={resources}
          showsNamespace={clusterScoped}
          listed={tree.listed}
          kept={states.view(uri, root)}
          onLook={(view) => {
            states.look(uri, root, view);
          }}
          onOpen={onOpen}
          onFold={(id, folded) => {
            states.fold(uri, root, id, folded);
          }}
        >
          {switcher}
        </Canvas>
      </Suspense>
      <Notes tree={tree} unsaid={unsaid} untold={untold} />
    </div>
  );
}

/** What the canvas does not show: what is still to come or could not be read. */
function Notes({
  tree,
  unsaid,
  untold,
}: {
  tree: Tree;
  unsaid: React.ReactNode;
  untold: readonly React.ReactNode[];
}) {
  const lined = useClusterLine();
  const { told, unread } = readOf(tree, lined);
  const none =
    !unread &&
    !tree.unsaid &&
    tree.owners.length + tree.owned.length + tree.unavailable.length === 0;
  if (!unread && !tree.unsaid && !none && told.length + untold.length === 0)
    return null;
  return (
    <div
      aria-live="polite"
      className="absolute bottom-2 left-2 flex max-h-1/2 max-w-[min(30rem,calc(100%-1rem))] flex-col gap-1 overflow-auto rounded-lg bg-popover px-3 py-2 text-label shadow-md"
    >
      {none && (
        <p className="text-support">Nothing owns it, and it owns nothing.</p>
      )}
      {unsaid}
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
      {untold}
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
  const ref = { group, version: "", kind, namespace: null, name: "" };
  const resource = refResource(resources, ref) ?? {
    kind,
    gvr: { group, version: "", resource: `${kind.toLowerCase()}s` },
  };
  return (
    <p>
      <StatusDot tone="warn" className="mr-1.5 align-middle" />
      Health unknown for {rows} {inWords(resource, rows)}
      <span className="block text-support">
        {extension}: {message}
      </span>
    </p>
  );
}
