import { useEffect, useState } from "react";
import { History as HistoryIcon } from "lucide-react";
import type { History, Revision, ViewState } from "@twigo/protocol";
import {
  ActionBar,
  DataGrid,
  EmptyState,
  StatusLabel,
  type GridColumn,
  type GridItem,
} from "@twigo/ui";
import {
  useChanges,
  useListRegistration,
  useWorkbench,
  type Lookup,
} from "@twigo/workbench";
import { Age } from "../object/values";
import { ViewStatus } from "../ViewStatus";
import {
  ROLLOUT_CURRENT,
  ROLLOUT_MARKED,
  ROLLOUT_OLDER,
  ROLLOUT_PAGE,
  ROLLOUT_PAIR,
} from "./keys";
import type { RevisionMarks } from "./marks";
import { revisionsOf } from "./workload";

const COLUMNS: readonly GridColumn[] = [
  { id: "revision", title: "Revision", width: 200, numeric: true },
  { id: "images", title: "Images", width: 280 },
  { id: "cause", title: "Change Cause", width: 280, grow: true },
  { id: "pods", title: "Pods", width: 72, align: "end", numeric: true },
  { id: "created", title: "Created", width: 72, align: "end", coverable: true },
];

/** Inside the grid the workload's own verbs are not the selected row's: the grid keeps its Space and its `/`. */
const GRID_KEYS = { "resource.selected": false, listMarked: false };

/**
 * A workload's revisions newest first (ARCHITECTURE 4.3): the ReplicaSets of
 * a Deployment, the ControllerRevisions of a StatefulSet or a DaemonSet, the
 * one the workload runs marked Current and a renumbered one saying what it
 * was. Marks are by the revision's name; two of them offer their comparison,
 * and the menu of the selected row rolls back to it, compares it with the
 * one before it or opens it.
 */
export function RevisionHistory({
  editor,
  owner,
  history,
  marks,
  onReopen,
}: {
  /** The workload's address, which the tabs it opens name. */
  editor: string;
  /** What holds the marks: the workload's own editor, or the list editor whose inspector shows it. */
  owner: string;
  history: History;
  marks: RevisionMarks;
  onReopen: () => void;
}) {
  const workbench = useWorkbench();
  useChanges(marks.changes);
  useChanges(workbench.menus.changes);
  useChanges(workbench.commands.changes);
  useChanges(workbench.keys.changes);
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const [selected, setSelected] = useState<string | undefined>(undefined);
  const register = useListRegistration(GRID_KEYS, ["peek", "filter"]);
  const { revisions, problem } = history;
  const marked = marks.listed(owner, revisions);
  const pair = marked.length === 2;
  useEffect(() => {
    if (!element) return;
    const scope = workbench.keys.scope(element);
    scope.set(ROLLOUT_PAGE, owner);
    scope.set(ROLLOUT_MARKED, marked.length > 0);
    scope.set(ROLLOUT_PAIR, pair);
    return () => {
      scope.dispose();
    };
  }, [workbench.keys, element, owner, marked.length, pair]);
  const lookup = workbench.keys.lookup(element);
  const keyed =
    (keys: Readonly<Record<string, boolean>>): Lookup =>
    (key) =>
      key in keys ? keys[key] : lookup(key);

  if (problem) {
    return (
      <ViewStatus
        status={refusedAs(problem, revisionsOf(editor))}
        what="the revisions"
        onRetry={onReopen}
      />
    );
  }
  if (revisions.length === 0) {
    return (
      <EmptyState icon={HistoryIcon} title="No revisions">
        Kubernetes keeps none of this workload&apos;s revisions.
      </EmptyState>
    );
  }
  const current =
    selected !== undefined && revisions.some(({ name }) => name === selected)
      ? selected
      : revisions[0]?.name;
  const at = revisions.findIndex(({ name }) => name === current);
  const row = revisions[at];
  const older = revisions[at + 1];
  const item = (index: number): GridItem<Revision, never> | undefined => {
    const revision = revisions[index];
    return (
      revision && {
        type: "row",
        id: revision.name,
        data: revision,
      }
    );
  };
  const ends = (names: readonly string[]) => {
    const [to, from] = names;
    return { from, to };
  };
  return (
    <div ref={setElement} className="relative h-full min-h-48">
      <DataGrid<Revision, never>
        label="Revisions"
        columns={COLUMNS}
        length={revisions.length}
        query={`${editor}\n${String(revisions.length)}`}
        item={item}
        indexOf={(id) => revisions.findIndex(({ name }) => name === id)}
        onRange={() => undefined}
        selected={current}
        onSelect={setSelected}
        onActivate={() => undefined}
        onOpen={(id) => {
          void workbench.commands.execute("k8s.rollout.revision.open", lookup, {
            editor,
            revision: id,
          });
        }}
        marked={new Set(marked)}
        onMark={(names, on) => {
          marks.mark(owner, names, on);
        }}
        menu={
          row === undefined
            ? []
            : workbench.actions(
                "rollout/revision",
                keyed({
                  [ROLLOUT_CURRENT]: row.current,
                  [ROLLOUT_OLDER]: older !== undefined,
                }),
                {
                  editor,
                  revision: row.name,
                  ...(older !== undefined && { previous: older.name }),
                },
              )
        }
        loading={false}
        cell={(revision, column) => {
          switch (column.id) {
            case "revision":
              return <RevisionNumber revision={revision} />;
            case "images":
              return revision.restart ? (
                <span className="text-support">Restart</span>
              ) : (
                <span className="truncate">{revision.images.join(", ")}</span>
              );
            case "cause":
              return revision.cause ? (
                <span className="truncate">{revision.cause}</span>
              ) : (
                <span className="text-quiet" />
              );
            case "pods":
              return revision.pods ? (
                <span
                  className={revision.pods.desired === 0 ? "text-quiet" : ""}
                >
                  {`${String(revision.pods.ready)}/${String(revision.pods.desired)}`}
                </span>
              ) : (
                <span className="text-quiet" />
              );
            default:
              return <Age at={revision.created} />;
          }
        }}
        register={register}
      />
      {marked.length > 0 && (
        <div className="absolute bottom-3 left-1/2 z-[5] -translate-x-1/2">
          <ActionBar
            actions={workbench.actions(
              "rollout/marked",
              keyed({ [ROLLOUT_MARKED]: true, [ROLLOUT_PAIR]: pair }),
              { editor, ...(pair && ends(marked)) },
            )}
          >
            <span className="px-2 tabular-nums">
              <span className="font-semibold">{marked.length}</span> marked
            </span>
          </ActionBar>
        </div>
      )}
    </div>
  );
}

function RevisionNumber({ revision }: { revision: Revision }) {
  const parts = [
    revision.number > 0 && <span key="number">{revision.number}</span>,
    revision.earlier.length > 0 && (
      <span key="earlier" className="text-support">
        was {revision.earlier.join(", ")}
      </span>
    ),
    revision.current && (
      <StatusLabel key="current" tone="ok" className="font-semibold">
        Current
      </StatusLabel>
    ),
  ].filter((part) => part !== false);
  return (
    <span className="flex items-baseline gap-2">
      {parts.flatMap((part, at) => (at === 0 ? [part] : [" ", part]))}
    </span>
  );
}

/** The state a refused list has for the refusal that kept the revisions from being read. */
function refusedAs(
  problem: NonNullable<History["problem"]>,
  resource: string,
): ViewState {
  if (problem.kind === "forbidden")
    return { state: "forbidden", verb: "list", resource };
  if (problem.kind === "unauthorized") return { state: "unauthorized" };
  return { state: "error", error: problem };
}
