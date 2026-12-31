import {
  useEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentProps,
  type ReactNode,
} from "react";
import { Copy, SquareArrowOutUpRight, X } from "lucide-react";
import type { ObjectQuery, ObjectRef } from "@twigo/protocol";
import { ActionRow, cn, IconButton, PropertyList } from "@twigo/ui";
import { useChanges, useScopeKeys, useWorkbench } from "@twigo/workbench";
import { columnRule, rowTone } from "./columns";
import { useResources } from "./discovery";
import { offeredKey, rowActions } from "./extensions/actions";
import { decideRows } from "./list/alarm";
import { CellView, type ShownColumn } from "./list/cells";
import { noContainerRuns } from "./object/noContainerRuns";
import { ObjectHeader } from "./object/ObjectHeader";
import { LABEL_COLUMN, ObjectContent } from "./object/ObjectContent";
import { ObjectViews } from "./object/ObjectViews";
import { TreeTab } from "./object/tree/TreeTab";
import { objectTabs, viewOf } from "./object/tabs";
import { Vitals } from "./object/Vitals";
import { useHeader } from "./object/useHeader";
import { foundTone, worse } from "./object/verdict";
import { useSecretReveal } from "./object/reveal";
import { hasUsage } from "./object/figures";
import { OBJECT_FILTERED, OBJECT_URI, useFiltered } from "./object/pageStates";
import { refResource, refUri, useObject } from "./object/useObject";
import { cellsOf, objectOf, type Selected, type Selection } from "./selection";
import type { ListServices } from "./services";
import { isTabular } from "./tabular";
import { objectUri } from "./uri";
import { markKeys } from "./rollout/keys";
import { RevisionHistory } from "./rollout/RevisionHistory";
import { useReopen } from "./useReopen";
import { useVisible } from "./useVisible";
import { ViewStatus } from "./ViewStatus";

const MIN_WIDTH = 320;
const DEFAULT_WIDTH = 470;

/** How long the selection rests on a row before its object opens (ARCHITECTURE 4.3). */
export const DWELL_MS = 150;

/**
 * A row's details (ARCHITECTURE 4.3): beside the list as an inspector,
 * or over it where the editor is too narrow, as Lens's drawer. Once the
 * selection rests on the row its object opens and follows its changes;
 * until then the row's cells stand in. A header says what it is, its
 * state and owner, then the commands of `resource/details`, then the
 * object's views as tabs. Its left edge resizes it.
 */
export function Details(props: Omit<ComponentProps<typeof Panel>, "onReopen">) {
  const [key, reopen] = useReopen();
  const { marks } = props.services;
  const { uri } = props;
  const object = objectOfSelected(props.space, props.selected);
  useEffect(
    () => () => {
      marks.clear(uri);
    },
    [marks, uri, object],
  );
  return <Panel key={key} {...props} onReopen={reopen} />;
}

function objectOfSelected(space: string, selected: Selected): string {
  const { namespace, name } = objectOf(selected);
  return objectUri({
    space,
    gvr: selected.gvr,
    ...(namespace !== undefined && { namespace }),
    name,
  });
}

function Panel({
  uri,
  selected,
  space,
  services,
  docked,
  onSecondPress,
  onOpen,
  onClose,
  onReopen,
}: {
  /** The list editor the row is in. */
  uri: string;
  selected: Selected;
  space: string;
  services: ListServices;
  /** Beside the list rather than over it. */
  docked: boolean;
  onSecondPress?: (() => void) | undefined;
  /** Opens the editor of an object they link to beside the list. */
  onOpen: (uri: string) => void;
  onClose: () => void;
  onReopen: () => void;
}) {
  const workbench = useWorkbench();
  const { backend, frames, keys, menus } = workbench;
  const { discovery, marks, selection, states } = services;
  useChanges(states.changes);
  useChanges(marks.changes);
  useChanges(menus.changes);
  useChanges(keys.changes);
  const resources = useResources(discovery, space);
  const [element, setElement] = useState<HTMLElement | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const { gvr, kind, namespaced, row } = selected;
  const { namespace, name } = objectOf(selected);
  const { group, version, resource } = gvr;
  const object = objectOfSelected(space, selected);
  const query: ObjectQuery = useMemo(
    () => ({
      space,
      gvr: { group, version, resource },
      namespaced,
      namespace: namespace ?? null,
      name,
    }),
    [space, group, version, resource, namespaced, namespace, name],
  );
  const [rested, setRested] = useState<ObjectQuery | undefined>(undefined);
  useEffect(() => {
    const timer = setTimeout(() => {
      setRested(query);
    }, DWELL_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [query]);
  const tab = viewOf(states.detailsTab(uri), gvr);
  const visible = useVisible();
  const asked = tab === "overview" && visible && hasUsage(gvr);
  const { snapshot, values, id } = useObject(
    backend,
    frames,
    rested === query ? query : undefined,
    {
      overview: true,
      manifest: tab === "yaml",
      events: tab === "events",
      tree: tab === "tree",
      usage: asked,
      history: tab === "history",
    },
    visible,
  );
  const reveal = useSecretReveal(id);
  const open = (target: ObjectRef) => {
    if (resources.state !== "ready") return;
    const next = refUri(space, resources.value, target);
    if (next) onOpen(next);
  };
  const header = snapshot.overview?.header;
  const owner = header?.owner ?? undefined;
  const ownerGvr =
    owner && resources.state === "ready"
      ? refResource(resources.value, owner)?.gvr
      : undefined;
  const cellOf = (column: string) => {
    const cell = cellsOf(selected)(column);
    return typeof cell === "string" ? cell : undefined;
  };
  const { verdict, strip, line } = useHeader({
    gvr,
    header,
    found: worse(
      foundTone(snapshot.overview),
      rowTone(selected.columns, selected.row),
    ),
    usage: snapshot.usage,
    row: cellOf,
  });
  const idle = noContainerRuns(snapshot.overview);
  const page = tab === "overview";
  const filtered = useFiltered(services.pages, uri) && page;
  const held =
    tab === "history"
      ? marks.listed(uri, snapshot.history?.revisions ?? []).length
      : 0;
  useScopeKeys(element, {
    "resource.actions": offeredKey(header?.actions),
    "resource.noContainerRuns": idle,
    pageFocus: page,
    [OBJECT_URI]: page ? uri : undefined,
    [OBJECT_FILTERED]: filtered,
    ...markKeys(uri, held),
  });
  const lookup = keys.lookup(element);

  return (
    <DetailsFrame
      label={`${kind} details`}
      docked={docked}
      onSecondPress={onSecondPress}
      onElement={setElement}
    >
      <ObjectHeader
        object={object}
        gvr={gvr}
        kind={kind}
        name={name}
        generated={row.generated}
        controls={
          <>
            <IconButton
              icon={Copy}
              label="Copy Name"
              onClick={() => {
                void workbench.commands.execute(
                  "k8s.resource.copyName",
                  lookup,
                );
              }}
            />
            <IconButton
              icon={SquareArrowOutUpRight}
              label="Open in an editor"
              onClick={() => {
                void workbench.commands.execute(
                  "k8s.resource.openEditor",
                  lookup,
                );
              }}
            />
            <IconButton
              icon={X}
              label="Close details"
              keys="esc"
              onClick={onClose}
            />
          </>
        }
        namespace={namespace}
        owner={owner && { target: owner, gvr: ownerGvr }}
        node={header?.node ?? undefined}
        // A workload's row dates its youngest pod, not its object.
        created={
          header?.created ??
          (selected.object ? undefined : (row.created ?? undefined))
        }
        verdict={verdict}
        sentence={header?.sentence ?? []}
        verdictLine={line}
        onOpen={open}
        actions={
          <ActionRow
            label={`${kind} actions`}
            actions={workbench.actions("resource/details", lookup)}
          />
        }
      />
      <ObjectViews
        tab={tab}
        tabs={objectTabs(gvr)}
        snapshot={snapshot}
        onChange={(next) => {
          states.setDetailsTab(uri, next);
        }}
        pages={services.pages}
        onLeave={() => scroller.current?.focus()}
        uri={uri}
        kind={kind}
      />
      {page && <Vitals cells={strip} verdict={verdict} />}
      <div className="min-h-0 flex-1 overflow-auto">
        {snapshot.overview || tab !== "overview" ? (
          <ObjectContent
            tab={tab}
            space={space}
            states={services.overviews}
            kind={`${group}/${resource}`}
            pages={services.pages}
            scroller={scroller}
            uri={uri}
            object={`${namespace ?? ""}/${name}`}
            address={object}
            snapshot={snapshot}
            values={values}
            reveal={reveal}
            rowActions={(offered) =>
              rowActions(workbench, lookup, gvr, offered)
            }
            tree={(tree) => (
              <TreeTab
                as="branches"
                tree={tree}
                self={{
                  group,
                  version,
                  kind,
                  namespace: namespace ?? null,
                  name,
                }}
                uri={uri}
                states={services.trees}
                resources={resources.state === "ready" ? resources.value : []}
                onOpen={open}
              />
            )}
            history={(history) => (
              <RevisionHistory
                editor={object}
                owner={uri}
                history={history}
                marks={services.marks}
                onReopen={onReopen}
              />
            )}
            onOpen={open}
            onReopen={onReopen}
            onEvents={() => {
              states.setDetailsTab(uri, "events");
            }}
            {...(namespace !== undefined && {
              onLogs: (choice) => {
                void workbench.commands.execute("k8s.logs.open", lookup, {
                  space,
                  gvr,
                  namespace,
                  name,
                  ...choice,
                });
              },
            })}
          />
        ) : (
          <>
            <ViewStatus
              status={snapshot.status}
              what="the object"
              onRetry={onReopen}
              inline
            />
            {!selected.object && (
              <Cells selected={selected} uri={uri} selection={selection} />
            )}
          </>
        )}
      </div>
    </DetailsFrame>
  );
}

/**
 * The column the details stand in: beside the list, or over it where the
 * editor is too narrow, as Lens's drawer, with its left edge resizing it. Its
 * width is the person's, kept with the part sizes (ARCHITECTURE 4.8).
 */
export function DetailsFrame({
  label,
  docked,
  onSecondPress,
  onElement,
  children,
}: {
  label: string;
  /** Beside the list rather than over it. */
  docked: boolean;
  /** Runs where the double click ends whose first press docked these under it; while given, they take no press. */
  onSecondPress: (() => void) | undefined;
  onElement: (element: HTMLElement | null) => void;
  children: ReactNode;
}) {
  const { sizes } = useWorkbench();
  useChanges(sizes.changes);
  const [dragged, setDragged] = useState<number>();
  const width =
    dragged ?? Math.max(MIN_WIDTH, sizes.get("inspector") ?? DEFAULT_WIDTH);
  const [element, setElement] = useState<HTMLElement | null>(null);
  useEffect(() => {
    onElement(element);
  }, [element, onElement]);
  return (
    <aside
      ref={setElement}
      aria-label={label}
      tabIndex={-1}
      style={{ width, ...(docked && { minWidth: MIN_WIDTH }) }}
      className={cn(
        "flex h-full max-w-[85%] flex-col border-l border-border bg-editor outline-none",
        docked
          ? "relative"
          : "absolute inset-y-0 right-0 z-10 animate-in shadow-lg animation-duration-150 slide-in-from-right-8",
      )}
    >
      <div
        role="separator"
        aria-orientation="vertical"
        aria-label="Resize details"
        onPointerDown={(event) => {
          event.preventDefault();
          const start = event.clientX;
          const from = element?.getBoundingClientRect().width ?? width;
          const target = event.currentTarget;
          let moved = false;
          target.setPointerCapture(event.pointerId);
          const move = (next: PointerEvent) => {
            moved = true;
            setDragged(
              Math.round(Math.max(MIN_WIDTH, from + start - next.clientX)),
            );
          };
          target.addEventListener("pointermove", move);
          target.addEventListener(
            "pointerup",
            () => {
              target.removeEventListener("pointermove", move);
              if (moved && element)
                sizes.set(
                  "inspector",
                  Math.round(element.getBoundingClientRect().width),
                );
              setDragged(undefined);
            },
            { once: true },
          );
        }}
        className="absolute inset-y-0 -left-1 z-10 w-2 cursor-col-resize"
      />
      {children}
      {onSecondPress && (
        <div
          onMouseDown={(event) => {
            event.preventDefault();
          }}
          onDoubleClick={onSecondPress}
          className="absolute inset-0 z-20"
        />
      )}
    </aside>
  );
}

/** The row's cells, wide columns included, until the object comes, each as its list draws it, with the measures a poll brought to the selection. */
function Cells({
  selected,
  uri,
  selection,
}: {
  selected: Selected;
  uri: string;
  selection: Selection;
}) {
  const measured = useSyncExternalStore(selection.watch, () =>
    selection.get(uri),
  );
  const row =
    measured?.row.id === selected.row.id ? measured.row : selected.row;
  const { gvr, columns } = selected;
  const every: ShownColumn[] = columns.map((column, index) => ({
    name: column.name,
    index,
    rule: columnRule(gvr, column),
  }));
  const shown = every.filter((column) => !column.rule.internal);
  const decision = decideRows(columns, shown)(row);
  return (
    <PropertyList
      className={cn("p-3 text-body", LABEL_COLUMN)}
      items={shown.map((column) => ({
        key: column.name,
        label: column.name,
        numeric:
          column.rule.figures ||
          isTabular(String(row.cells[column.index] ?? "")),
        value: <CellView row={row} column={column} {...decision} />,
      }))}
    />
  );
}
