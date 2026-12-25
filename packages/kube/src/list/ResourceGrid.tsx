import {
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
  type ComponentProps,
} from "react";
import { Columns3 } from "lucide-react";
import {
  isHelmList,
  isRefused,
  listQuery,
  showsRows,
  type Gvr,
  type Resource,
  type Row,
  type RowGroup,
  type Workload,
} from "@twigo/protocol";
import {
  ActionDropdown,
  COLUMN_MIN_WIDTH,
  Count,
  DataGrid,
  EmptyState,
  GUTTERS_WIDTH,
  StatusDot,
  useWidth,
  type GridColumn,
  type GridItem,
} from "@twigo/ui";
import {
  useChanges,
  useListRegistration,
  useWorkbench,
  type Lookup,
} from "@twigo/workbench";
import { CAPABILITY_PREFIXES } from "../capabilities";
import {
  byHealth,
  READY_COLUMN,
  STATUS_COLUMN,
  HEALTH,
  healthWords,
  ownSort,
  HEALTH_COLUMN,
  problemColumn,
  problemOf,
  rowFinished,
  rowTone,
  WORKLOAD_COLUMN,
  type ColumnRule,
} from "../columns";
import { lostIn, useLost } from "../connection";
import { inText, kindIcon, singularTitle } from "../kinds";
import { refResource } from "../object/useObject";
import { groupedBy } from "../presets";
import { rowState } from "../rowState";
import { cellsOf, objectOfRow, type Selected } from "../selection";
import type { ListServices } from "../services";
import { objectUri, type ListInput } from "../uri";
import { useVisible } from "../useVisible";
import { useReopen } from "../useReopen";
import { ViewStatus } from "../ViewStatus";
import { leavesOut, waitingLine } from "./listStatus";
import { decideRows } from "./alarm";
import { CellView } from "./cells";
import { drawn, isPods, KIND_LEAD, PODS_COLUMN } from "./drawn";
import { fitGrid } from "./fit";
import { useMosts } from "./mosts";
import {
  CAPTIONS,
  gridRuns,
  groupItemId,
  groupOf,
  itemId,
  linedIn,
} from "./items";
import { kindKeys } from "./kindKeys";
import { readColumns } from "./measures";
import { readsMetrics, sameBesidesMetrics } from "./metrics";
import { mayListWords, namespacesOf, whereWords } from "./scope";
import { useListView } from "./useListView";
import { WhyLine } from "./WhyLine";
import { SpokenName } from "./spoken";
import { spokenOf } from "./spokenOf";
import { KindName, SiblingName, WorkloadName } from "./workload";

/** A row of the grid: one of the list's, or a workload over its pods. */
type Listed = Row | Workload;

const rowOf = (listed: Listed): Row => ("row" in listed ? listed.row : listed);

/** Whether a column shows until the person says otherwise. */
const startsShown = ({
  priority,
  rule,
}: {
  priority: number;
  rule: ColumnRule;
}) => priority === 0 && !rule.startHidden;

/** The workload a pod's row is of, as the list says it. */
function workloadOver(selected: Selected): string | undefined {
  const over = cellsOf(selected)(WORKLOAD_COLUMN);
  return typeof over === "string" ? over : undefined;
}

/**
 * A list editor's rows (ARCHITECTURE 4.4): the editor's state and its
 * kind's preset make the query, Rust sorts, filters, groups and windows,
 * and the grid draws the window with each column's rule.
 */
export function ResourceGrid(
  props: Omit<ComponentProps<typeof Grid>, "onRetry">,
) {
  const [key, reopen] = useReopen();
  return <Grid key={key} {...props} onRetry={reopen} />;
}

function Grid({
  uri,
  input,
  resource,
  title,
  services,
  resources,
  details,
  endRoom,
  onActivate,
  onRetry,
}: {
  uri: string;
  input: ListInput;
  resource: Resource;
  /** The cluster's, which a workload's object is found in. */
  resources: readonly Resource[];
  /** Plural, as the side bar names the kind: "Pods". */
  title: string;
  services: ListServices;
  /**
   * Where the selected row's details show: beside the list, with that row's
   * actions, or over the list's right side, rows' ends included.
   */
  details: "beside" | "over" | undefined;
  /** Free room after the last row, for what floats over the list's foot. */
  endRoom: number;
  onActivate: () => void;
  onRetry: () => void;
}) {
  const workbench = useWorkbench();
  const {
    backend,
    frames,
    spaces,
    menus,
    keys,
    commands,
    catalog,
    editors,
    quickAccess,
    settings,
  } = workbench;
  const {
    connections,
    presets,
    states,
    selection,
    statuses,
    measures,
    capabilities,
  } = services;
  useChanges(spaces.changes);
  useChanges(settings.changes);
  useChanges(states.changes);
  useChanges(selection.changes);
  useChanges(menus.changes);
  useChanges(keys.changes);
  useChanges(measures.changes);
  useChanges(capabilities.changes);
  const { gvr } = input;
  const preset = useSyncExternalStore(presets.changes.subscribe, () =>
    presets.get(gvr),
  );
  const typed = states.text(uri) ?? input.text ?? "";
  // A text Rust refused leaves the rows as the one before left them.
  const text = states.refusal(uri, typed)?.kept ?? typed;
  const health = states.health(uri);
  const picked = health === null ? undefined : (health ?? input.health);
  const toggled = states.toggled(uri);
  const groupColumn = groupedBy(gvr, preset);
  const byWorkload = isPods(gvr) && groupColumn === WORKLOAD_COLUMN;
  const current = selection.get(uri);
  // Which workload holds the row of a pod gone to, only the list can say: they
  // all open until it brings the row, while its text is still the pod's name.
  const sought =
    byWorkload && current?.sought === true && typed === (input.text ?? "");
  // A sort by a column that the grouping leaves out waits for it to be back.
  const sortOf = () => {
    const sort = states.sort(uri);
    const leftOut =
      sort?.column === groupColumn ||
      (byWorkload && sort?.column === STATUS_COLUMN);
    return leftOut ? undefined : sort;
  };
  const query = listQuery({
    space: input.space,
    gvr,
    namespaced: resource.namespaced,
    namespaces: [...namespacesOf(spaces, input)],
    labelSelector: input.labels,
    text: text === "" ? null : text,
    columns: readColumns(
      gvr,
      preset.columns,
      measures.get(input.space, gvr),
      text,
      byWorkload,
    ),
    sort: sortOf() ?? ownSort(gvr),
    countBy: HEALTH_COLUMN,
    groupBy:
      groupColumn === undefined
        ? null
        : {
            column: groupColumn,
            closed: byWorkload && !sought,
            toggled: sought ? [] : [...toggled].sort(),
          },
    values: picked
      ? { column: HEALTH_COLUMN, values: [...HEALTH[picked].values] }
      : null,
    annotated: true,
  });
  const {
    snapshot,
    flash,
    query: shown,
    setWindow,
    setReads,
  } = useListView(backend, frames, query, true, settings.values["list.flash"]);
  useLost(connections, input.space, lostIn(snapshot, gvr));
  const refused = snapshot.textRefused;
  useEffect(() => {
    if (refused) states.refuseText(uri, refused);
  }, [states, uri, refused]);
  useEffect(() => {
    measures.learn(input.space, gvr, snapshot.columns);
  }, [measures, input.space, gvr, snapshot.columns]);
  const visible = useVisible();
  const [grid, setGrid] = useState<HTMLElement | null>(null);
  const gridRef = useRef<HTMLElement | null>(null);
  const width = useWidth(grid);
  // Rust groups nothing by a column the list lacks, such as Namespace in
  // a list of one namespace.
  const grouping =
    shown?.groupBy &&
    snapshot.columns.some(({ name }) => name === shown.groupBy?.column)
      ? shown.groupBy
      : undefined;
  const grouped = grouping?.column;
  const tree = snapshot.columns.some(
    ({ name, kind }) => name === grouped && kind === "workload",
  );

  const every = useMemo(
    () =>
      snapshot.columns
        .map((column, index) => ({
          index,
          priority: column.priority,
          ...drawn(gvr, snapshot.columns, column, index, tree),
        }))
        .sort(
          ({ rule: a }, { rule: b }) =>
            (a.place ?? Number.MAX_VALUE) - (b.place ?? Number.MAX_VALUE),
        ),
    [gvr, snapshot.columns, tree],
  );
  // A kind that wants a number of pods, whose names follow its icon.
  const owning = every.some((column) => column.rule.pods !== undefined);
  const { columns: chosenByName, widths: savedWidths } = preset;
  const chosen = useMemo(
    () =>
      every.filter(
        (column) =>
          column.rule.primary === true ||
          (column.name !== grouped &&
            !(tree && column.name === READY_COLUMN) &&
            !column.rule.problem &&
            (chosenByName[column.name] ?? startsShown(column))),
      ),
    [every, grouped, tree, chosenByName],
  );
  // A feed's own order is noted nowhere when its column leaves.
  const podsDrawn = every.some(({ pods }) => pods !== undefined);
  const sort = sortOf();
  const sorted = useMemo(
    () =>
      sort && podsDrawn && sort.column === READY_COLUMN
        ? { ...sort, column: PODS_COLUMN }
        : sort,
    [sort, podsDrawn],
  );
  const fitted = useMemo(
    () =>
      fitGrid({
        chosen,
        widths: savedWidths,
        room: width > 0 ? width - GUTTERS_WIDTH : Infinity,
        metrics: snapshot.metrics,
        sort: sorted,
      }),
    [chosen, savedWidths, width, snapshot.metrics, sorted],
  );
  const { columns, byName, mergedRoom, widths } = fitted;
  const icon =
    tree ||
    owning ||
    columns.some(({ rule }) => rule.primary && rule.cell === "object");
  const mosts = useMosts(
    gridRef,
    JSON.stringify([
      shown?.text,
      shown?.values,
      shown?.namespaces,
      shown?.groupBy?.column,
    ]),
    {
      columns,
      rows: snapshot.rows,
      groups: snapshot.groups,
      tree,
      lead: icon ? KIND_LEAD : 0,
    },
  );
  const gridColumns = useMemo(
    () =>
      fitted.gridColumns.map((column) => ({
        ...column,
        coverable: byName.get(column.id)?.rule.coverable,
        ...(mosts[column.id] !== undefined && { most: mosts[column.id] }),
        ...((tree || owning) && column.id === "Name" && { lead: KIND_LEAD }),
      })),
    [fitted, byName, tree, owning, mosts],
  );
  // While a new subscription has no columns yet, what was drawn stays drawn.
  const [drawnBefore, setDrawnBefore] = useState<readonly string[]>();
  const drawnNow = every.length > 0 ? [...byName.keys()] : undefined;
  if (drawnNow && drawnNow.join("\n") !== drawnBefore?.join("\n"))
    setDrawnBefore(drawnNow);
  const metrics = readsMetrics({
    measures:
      every.length > 0
        ? every.filter((column) => column.rule.metric).map(({ name }) => name)
        : measures.knows(input.space, gvr)
          ? [...measures.get(input.space, gvr)]
          : undefined,
    drawn: (name) =>
      every.length > 0
        ? byName.has(name)
        : drawnBefore
          ? drawnBefore.includes(name)
          : preset.columns[name] !== false,
    sort: query.sort,
    visible,
  });
  useEffect(() => {
    setReads({ metrics, seen: visible });
  }, [setReads, metrics, visible]);

  const lined = useMemo(() => linedIn(snapshot.runs), [snapshot.runs]);
  const runs = useMemo(
    () => gridRuns(snapshot.runs, { tree, owning }),
    [snapshot.runs, tree, owning],
  );
  const decide = useMemo(
    () =>
      decideRows(
        (row) => rowTone(snapshot.columns, row),
        (row) => rowFinished(snapshot.columns, row),
        columns,
      ),
    [snapshot.columns, columns],
  );
  const problemAt = useMemo(
    () => problemColumn(gvr, snapshot.columns),
    [gvr, snapshot.columns],
  );
  const cell = useCallback(
    (listed: Listed, column: GridColumn) => {
      const shownColumn = byName.get(column.id);
      if (!shownColumn) return undefined;
      const row = rowOf(listed);
      if (shownColumn.rule.cell === "object")
        return (
          <SpokenName
            resources={resources}
            printed={String(row.cells[shownColumn.index] ?? "")}
          />
        );
      if (tree) {
        if (column.id === "Name")
          return "row" in listed ? (
            <WorkloadName
              workload={listed}
              at={shownColumn.index}
              resources={resources}
            />
          ) : (
            <SiblingName row={listed} at={shownColumn.index} />
          );
        if (column.id === "Namespace" && !("row" in listed)) return null;
      } else if (owning && column.id === "Name") {
        return (
          <KindName
            gvr={gvr}
            row={row}
            name={String(row.cells[shownColumn.index])}
          />
        );
      }
      const { tone, alarmed, finished, statusToned } = decide(row);
      const { cell } = shownColumn.rule;
      return (
        <CellView
          row={row}
          column={shownColumn}
          tone={tone}
          alarmed={alarmed}
          finished={finished}
          statusToned={statusToned}
          problem={
            shownColumn.rule.word ? problemOf(problemAt, row) : undefined
          }
          max={
            cell === "cpu" || cell === "memory"
              ? (snapshot.largest?.[cell] ?? 0)
              : undefined
          }
        />
      );
    },
    [byName, decide, problemAt, tree, owning, gvr, resources, snapshot.largest],
  );
  // What a feed's warning says, where the column that wraps over both lines is not drawn.
  const said = every.find(({ rule }) => rule.wraps)?.index;
  const line = useCallback(
    (listed: Listed) => {
      const row = rowOf(listed);
      if (row.why)
        return <WhyLine why={row.why} tone={decide(row).tone ?? "idle"} />;
      return (
        said !== undefined && (
          <span className="text-content">{row.cells[said]}</span>
        )
      );
    },
    [decide, said],
  );
  const item = (index: number): GridItem<Listed, RowGroup> | undefined => {
    const slot = snapshot.items[index - snapshot.start];
    if (slot === undefined) return undefined;
    if (typeof slot === "string") {
      const row = snapshot.rows.get(slot);
      if (!row) return undefined;
      const { tone } = decide(row);
      return {
        type: "row",
        id: row.id,
        data: row,
        // A pod under its workload has no band, which its workload's row has.
        ...(tree
          ? { child: true }
          : (tone === "error" || tone === "warn") && { tone }),
        ...(lined(index) && { lined: true }),
      };
    }
    if ("caption" in slot)
      return {
        type: "caption",
        id: itemId(slot),
        text: CAPTIONS[slot.caption],
      };
    const group = snapshot.groups.get(slot.group);
    if (!group) return undefined;
    if (tree && group.workload) {
      const { tone } = decide(group.workload.row);
      return {
        type: "row",
        id: groupItemId(slot.group),
        data: group.workload,
        open: slot.open,
        ...(!subjectOf(group.workload) && { menu: false }),
        ...((tone === "error" || tone === "warn") && { tone }),
        ...(lined(index) && { lined: true }),
      };
    }
    return {
      type: "group",
      id: groupItemId(slot.group),
      data: group,
      open: slot.open,
    };
  };
  const indexOf = (id: string) => {
    const at = snapshot.items.findIndex((slot) => itemId(slot) === id);
    return at < 0 ? -1 : snapshot.start + at;
  };
  const onRange = useCallback(
    (start: number, end: number) => {
      const screen = Math.max(end - start, 40);
      setWindow(Math.max(0, start - screen), end + screen);
    },
    [setWindow],
  );

  useEffect(() => {
    statuses.set(uri, {
      title,
      query: shown,
      total: snapshot.total,
      status: snapshot.status,
      parts: snapshot.parts,
      columns: snapshot.columns,
      counts: snapshot.counts,
      joined: snapshot.joined,
    });
  }, [statuses, uri, title, shown, snapshot]);
  useEffect(
    () => () => {
      statuses.set(uri, undefined);
    },
    [statuses, uri],
  );

  /** What a row is: one of the list's kind, or the object its workload opens. */
  const subjectOf = useCallback(
    (listed: Listed) => {
      if (!("row" in listed))
        return {
          resource,
          object: objectOfRow(listed.id, resource.namespaced),
        };
      const { object } = listed;
      const found = object && refResource(resources, object);
      return found
        ? {
            resource: found,
            object: {
              name: object.name,
              ...(found.namespaced &&
                object.namespace !== null && {
                  namespace: object.namespace,
                }),
            },
          }
        : undefined;
    },
    [resource, resources],
  );
  const select = (listed: Listed) => {
    const subject = subjectOf(listed);
    if (!subject) {
      selection.clear(uri);
      return;
    }
    selection.set(uri, {
      gvr: "row" in listed ? subject.resource.gvr : gvr,
      kind: subject.resource.kind,
      namespaced: subject.resource.namespaced,
      columns: snapshot.columns,
      row: rowOf(listed),
      ...("row" in listed && { object: subject.object }),
    });
  };
  // Where the cell is of the object that each row of a feed speaks of.
  const speaks = every.find(({ rule }) => rule.cell === "object")?.index;
  /** Opens the object a row speaks of, where the cluster serves its kind. */
  const openSpoken = (listed: Listed) => {
    if (speaks === undefined) return false;
    const { id, cells } = rowOf(listed);
    const spoken = spokenOf(resources, String(cells[speaks] ?? ""));
    if (!spoken?.resource) return false;
    const { gvr, namespaced } = spoken.resource;
    const { namespace } = objectOfRow(id, resource.namespaced);
    editors.pin(uri);
    editors.open(
      objectUri({
        space: input.space,
        gvr,
        ...(namespaced && namespace !== undefined && { namespace }),
        name: spoken.name,
      }),
    );
    return true;
  };
  const filter = JSON.stringify([
    text,
    picked ?? null,
    resource.namespaced ? [...query.namespaces].sort() : [],
  ]);
  useEffect(() => {
    selection.filter(uri, filter);
  }, [selection, uri, filter]);

  const workload = current?.object
    ? snapshot.groups.get(current.row.id)?.workload
    : undefined;
  const live = workload?.row ?? (current && snapshot.rows.get(current.row.id));
  const changed =
    live !== undefined &&
    (!sameBesidesMetrics(live, current?.row, every) ||
      snapshot.columns !== current?.columns);
  // As the static pods of a workload become those of another node.
  const stands = workload && subjectOf(workload)?.object;
  const another =
    workload !== undefined &&
    (stands?.name !== current?.object?.name ||
      stands?.namespace !== current?.object?.namespace);
  useEffect(() => {
    if (another) selection.clear(uri);
  }, [another, selection, uri]);
  useEffect(() => {
    if (!changed || !current || another) return;
    const { reveal: _, sought, ...kept } = current;
    const next = { ...kept, columns: snapshot.columns, row: live };
    const over = sought && workloadOver(next);
    if (over) states.openWorkload(uri, over);
    // Its pods go to the Rollout that owns it, if one does, once its row is read.
    const moves = over && over.startsWith("ReplicaSet.apps/");
    selection.set(uri, { ...next, ...(moves && { sought }) });
  }, [
    changed,
    another,
    current,
    live,
    selection,
    states,
    uri,
    snapshot.columns,
  ]);
  useEffect(() => {
    if (live && !changed) selection.measure(uri, live);
  }, [selection, uri, live, changed]);

  const register = useListRegistration();
  const registerGrid = useCallback(
    (element: HTMLElement, controller: Parameters<typeof register>[1]) => {
      gridRef.current = element;
      setGrid(element);
      const unregister = register(element, controller);
      const forget = editors.focus.register(uri, element);
      return () => {
        forget();
        unregister();
        setGrid(null);
      };
    },
    [register, editors, uri, setGrid],
  );
  const problem = isRefused(snapshot.status);
  // The problem takes the grid's place, and with it the focus it held, which
  // falls to the page.
  useLayoutEffect(() => {
    if (problem) editors.keepFocus("editor");
  }, [problem, editors]);
  const lookup = keys.lookup(grid);
  const referenced = CAPABILITY_PREFIXES.flatMap((prefix) =>
    commands.referenced(prefix),
  );
  // The grid selects a row before it runs one of its icons, so they show
  // and run as for a selected row, with that row's own state and what RBAC
  // answers for it once the pointer rests on it.
  const rowLookup = (
    listed: Listed,
    subject: NonNullable<ReturnType<typeof subjectOf>>,
  ): Lookup => {
    if (rowOf(listed).id === current?.row.id)
      return keys.overlay(lookup, { "resource.selected": true });
    return keys.overlay(lookup, {
      ...kindKeys(subject.resource),
      ...rowState(
        subject.resource,
        "row" in listed
          ? undefined
          : cellsOf({
              gvr,
              kind: resource.kind,
              namespaced: resource.namespaced,
              columns: snapshot.columns,
              row: listed,
            }),
      ),
      ...capabilities.hovered(
        uri,
        subject.resource.gvr,
        subject.object,
        referenced,
      ),
      "resource.selected": true,
    });
  };

  if (problem)
    return (
      <ViewStatus
        status={snapshot.status}
        what={inText(title)}
        onRetry={onRetry}
        {...(resource.namespaced &&
          query.namespaces.length === 0 && {
            onChoose: () => {
              quickAccess.show("ns ");
            },
          })}
        {...(isHelmList(gvr) && {
          releases: {
            where:
              query.namespaces.length === 0
                ? "this cluster"
                : query.namespaces.join(", "),
          },
        })}
      />
    );

  const parent = tree && current ? workloadOver(current) : undefined;
  const toggle = (group: string) => {
    if (!sought) {
      states.toggleGroup(uri, group);
      return;
    }
    // All are open for the pod gone to, which the person waits for no longer.
    states.openOnly(
      uri,
      [...snapshot.groups.keys()].filter((each) => each !== group),
    );
    // The grid may have chosen another row on its way here.
    const chosen = selection.get(uri);
    if (!chosen) return;
    const { sought: _, ...kept } = chosen;
    selection.set(uri, kept);
  };

  const Icon = kindIcon(gvr);
  const things = inText(title);
  const filtered = text !== "" || picked !== undefined;
  const scope = resource.namespaced ? query.namespaces : [];
  const narrowed = scope.length > 0;
  const where = leavesOut(snapshot.parts)
    ? "the namespaces shown"
    : (mayListWords(snapshot.parts) ?? whereWords(spaces, input.space, scope));
  return (
    <DataGrid<Listed, RowGroup>
      label={title}
      tree={tree}
      endRoom={endRoom}
      columns={gridColumns}
      widths={widths}
      onResize={(column, width) => {
        presets.resize(
          gvr,
          column,
          Math.max(COLUMN_MIN_WIDTH, width - mergedRoom(column)),
        );
      }}
      sort={sorted ?? null}
      ownOrder
      onSort={(sort) => {
        states.setSort(
          uri,
          sort && podsDrawn && sort.column === PODS_COLUMN
            ? { ...sort, column: READY_COLUMN }
            : (sort ?? undefined),
        );
      }}
      runs={runs}
      query={JSON.stringify(shown)}
      item={item}
      indexOf={indexOf}
      onRange={onRange}
      cell={cell}
      line={line}
      group={(group) => (
        <GroupHeader
          group={group}
          gvr={gvr}
          what={group.rows === 1 ? singularTitle(resource.kind) : inText(title)}
        />
      )}
      onToggle={(id) => {
        const group = groupOf(id);
        if (group !== undefined) toggle(group);
      }}
      {...(speaks !== undefined && {
        onEnter: (_: string, listed: Listed) => {
          if (!openSpoken(listed)) onActivate();
        },
      })}
      selected={
        current &&
        (current.object ? groupItemId(current.row.id) : current.row.id)
      }
      selectedParent={parent && groupItemId(parent)}
      onSelect={(_, listed) => {
        select(listed);
      }}
      onActivate={(id, listed) => {
        const group = groupOf(id);
        // A row that opens no object, such as static pods of one name, opens.
        if (group !== undefined && !subjectOf(listed)) toggle(group);
        else {
          // One that opened no object when the cursor came to it.
          if (!current) select(listed);
          onActivate();
        }
      }}
      onOpen={(_, listed) => {
        select(listed);
        if (openSpoken(listed) || !subjectOf(listed)) return;
        void commands.execute(
          isHelmList(gvr) ? "k8s.helm.release.open" : "k8s.resource.openEditor",
          lookup,
        );
      }}
      marked={selection.marks(uri)}
      onMark={(ids, marked) => {
        selection.mark(uri, ids, marked);
      }}
      menu={workbench.actions("resource/context", lookup)}
      inline={
        details === "over"
          ? undefined
          : (listed) => {
              const subject = subjectOf(listed);
              return !subject ||
                (details === "beside" && rowOf(listed).id === current?.row.id)
                ? []
                : workbench
                    .actions("resource/details", rowLookup(listed, subject))
                    .flat()
                    .filter((action) => action.pinned)
                    .slice(0, 2);
            }
      }
      onRest={(listed) => {
        const subject = subjectOf(listed);
        return !subject || rowOf(listed).id === current?.row.id
          ? () => undefined
          : capabilities.askHovered(
              uri,
              input.space,
              subject.resource.gvr,
              subject.object,
              referenced,
              catalog.list,
            );
      }}
      headerEnd={
        <ActionDropdown
          label="Choose columns"
          title="Columns"
          keepOpen
          actions={[
            every
              .filter(
                ({ name, rule }) =>
                  !rule.primary &&
                  !(tree && name === READY_COLUMN) &&
                  !rule.problem &&
                  !rule.internal,
              )
              .map((column) => ({
                id: column.name,
                label: column.rule.title ?? column.name,
                checked: preset.columns[column.name] ?? startsShown(column),
                run: () => {
                  presets.showColumn(
                    gvr,
                    column.name,
                    !(preset.columns[column.name] ?? startsShown(column)),
                  );
                },
              })),
          ]}
        >
          <button
            type="button"
            className="flex size-6 items-center justify-center rounded-md outline-none hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)] data-[state=open]:bg-row-hover"
          >
            <Columns3 aria-hidden className="size-3.5" />
          </button>
        </ActionDropdown>
      }
      loading={!showsRows(snapshot.status)}
      waiting={waitingLine(snapshot.status)}
      empty={
        filtered ? (
          <EmptyState
            icon={Icon}
            title={`No matching ${things} in ${where}`}
            action={{
              label: "Clear filters",
              onClick: () => {
                states.setText(uri, "");
                states.setHealth(uri, null);
              },
            }}
            className="py-16"
          >
            <p>No {things} match the filters.</p>
          </EmptyState>
        ) : (
          <EmptyState
            icon={Icon}
            title={`No ${things} in ${where}`}
            className="py-16"
          >
            <p>
              {leavesOut(snapshot.parts)
                ? "The namespaces that are not ready are left out; the note beside the filter says which."
                : snapshot.parts.omitted > 0
                  ? `Nothing of this kind exists in them, and these credentials may not list ${isHelmList(gvr) ? "Secrets" : things} in the other ${String(snapshot.parts.omitted)}.`
                  : narrowed
                    ? "Nothing of this kind exists in these namespaces."
                    : "Nothing of this kind exists in the cluster."}
            </p>
          </EmptyState>
        )
      }
      flash={(id) => flash?.of(id)}
      register={registerGrid}
    />
  );
}

/** A group's value, its rows, and how many fail or wait (ARCHITECTURE 4.4). */
function GroupHeader({
  group,
  gvr,
  what,
}: {
  group: RowGroup;
  gvr: Gvr;
  what: string;
}) {
  const counts = byHealth(group.counts);
  const words = healthWords(gvr);
  return (
    <>
      <span className="truncate font-semibold text-content">
        {group.id === "" ? "None" : group.id}
      </span>
      <span className="text-support">
        <Count value={group.rows} /> {what}
      </span>
      {(["error", "warn"] as const)
        .filter((health) => counts[health] > 0)
        .map((health) => (
          <span key={health} className="inline-flex items-center gap-1.5">
            <StatusDot tone={health} />
            <Count value={counts[health]} tone={health} /> {words[health]?.name}
          </span>
        ))}
    </>
  );
}
