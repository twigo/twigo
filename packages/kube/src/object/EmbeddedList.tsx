import {
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
  type ComponentProps,
} from "react";
import {
  isRefused,
  listQuery,
  showsRows,
  type EmbeddedList as Spec,
  type ObjectRef,
  type Row,
} from "@twigo/protocol";
import {
  ACTIONS_WIDTH,
  Count,
  DataGrid,
  EmptyState,
  Frame,
  ROW_HEIGHT,
  TonedText,
  type GridItem,
  useWidth,
} from "@twigo/ui";
import {
  useChanges,
  useListRegistration,
  useWorkbench,
} from "@twigo/workbench";
import {
  cellTone,
  columnRule,
  rowFinished,
  rowTone,
  summaryColumn,
} from "../columns";
import { kindIcon } from "../kinds";
import { decideRows } from "../list/alarm";
import { CellView } from "../list/cells";
import { fitGrid } from "../list/fit";
import { gridRuns } from "../list/items";
import { useNameMost } from "../list/nameWidth";
import { readsMetrics } from "../list/metrics";
import { whereWords } from "../list/scope";
import { useListView } from "../list/useListView";
import { objectOf } from "../selection";
import { useReopen } from "../useReopen";
import { useVisible } from "../useVisible";
import { ViewStatus } from "../ViewStatus";
import type { OverviewStates } from "./overviewStates";

/**
 * Inside a row's details, the list editor's selection and marks are not
 * this list's, so its resource keys find no row here; and Space stays with
 * it rather than hide the details, and `/` opens the filter of the page it
 * is in rather than the editor's.
 */
const EMBEDDED_KEYS = { "resource.selected": false, listMarked: false };

/** Rows an embedded list shows before it scrolls. */
const VISIBLE = 8;
const HEADER = 28;
/** The frame's border on each side of the grid. */
const FRAME_BORDER = 2;

/**
 * A live list inside an Overview (ARCHITECTURE 4.3), such as a workload's
 * pods: a query view of the object's space like any list, with the
 * columns the server prints first, its rows counted by their status, and
 * a row opening its object. As its width falls its columns leave in the
 * order a list's do (4.4).
 */
export function EmbeddedList(
  props: Omit<ComponentProps<typeof Embedded>, "onReopen">,
) {
  const [key, reopen] = useReopen();
  return <Embedded key={key} {...props} onReopen={reopen} />;
}

function Embedded({
  list,
  space,
  states,
  kind,
  id,
  onOpen,
  onReopen,
}: {
  list: Spec;
  space: string;
  /** Where its sort and widths are kept, for every object of `kind`. */
  states: OverviewStates;
  kind: string;
  /** Its section's, which keys its state. */
  id: string;
  onOpen: (target: ObjectRef) => void;
  onReopen: () => void;
}) {
  const { backend, frames, spaces, settings } = useWorkbench();
  const register = useListRegistration(EMBEDDED_KEYS, ["peek", "filter"]);
  const { gvr } = list;
  const countBy = summaryColumn(gvr);
  useChanges(states.changes);
  useChanges(settings.changes);
  const sort = states.sort(kind, id);
  const widths = states.widths(kind, id);
  const [selected, setSelected] = useState<string>();
  const query = listQuery({
    space,
    gvr,
    namespaced: list.namespaced,
    namespaces: list.namespace === null ? [] : [list.namespace],
    fieldSelector: list.fieldSelector,
    owners: list.owners,
    sort,
    countBy,
  });
  const visible = useVisible();
  const {
    snapshot,
    flash,
    query: shown,
    setWindow,
    setMetrics,
  } = useListView(
    backend,
    frames,
    query,
    visible,
    settings.values["list.flash"],
  );
  const [element, setElement] = useState<HTMLElement | null>(null);
  const boxRef = useRef<HTMLElement | null>(null);
  const attach = useCallback((box: HTMLElement | null) => {
    boxRef.current = box;
    setElement(box);
  }, []);
  // 0 until the first measure, which comes after the first window.
  const width = useWidth(element);
  const every = snapshot.columns.map((column, index) => ({
    name: column.name,
    index,
    rule: columnRule(gvr, column),
    priority: column.priority,
  }));
  const { columns, byName, widened, gridColumns } = fitGrid({
    chosen: every.filter(
      (column) => column.name === "Name" || column.priority === 0,
    ),
    widths,
    room: width > 0 ? width - FRAME_BORDER - ACTIONS_WIDTH : Infinity,
    metrics: snapshot.metrics,
    sort,
  });
  const names = useMemo(() => {
    const at = snapshot.columns.findIndex(
      (column) => columnRule(gvr, column).primary,
    );
    return Array.from(snapshot.rows.values(), ({ cells }) =>
      String(cells[at] ?? ""),
    );
  }, [gvr, snapshot.columns, snapshot.rows]);
  const most = useNameMost(
    boxRef,
    names,
    JSON.stringify([shown?.namespaces, shown?.fieldSelector, shown?.owners]),
    { before: 0, tree: false },
  );
  const reads = readsMetrics({
    measures:
      every.length > 0
        ? every.filter((column) => column.rule.metric).map(({ name }) => name)
        : undefined,
    drawn: (name) => byName.has(name),
    sort,
    visible,
  });
  useEffect(() => {
    setMetrics(reads);
  }, [setMetrics, reads]);
  const decide = decideRows(
    (row) => rowTone(snapshot.columns, row),
    (row) => rowFinished(snapshot.columns, row),
    columns,
  );
  // Neither annotated nor grouped, so every item is a row without a second line.
  const item = (index: number): GridItem<Row, never> | undefined => {
    const id = snapshot.items[index - snapshot.start];
    const row = typeof id === "string" ? snapshot.rows.get(id) : undefined;
    if (!row) return undefined;
    const { tone } = decide(row);
    return {
      type: "row",
      id: row.id,
      data: row,
      ...((tone === "error" || tone === "warn") && { tone }),
    };
  };
  const onRange = useCallback(
    (start: number, end: number) => {
      const screen = Math.max(end - start, VISIBLE);
      setWindow(Math.max(0, start - screen), end + screen);
    },
    [setWindow],
  );
  const open = (row: Row) => {
    const { namespace, name } = objectOf({
      gvr,
      kind: list.kind,
      namespaced: list.namespaced,
      columns: snapshot.columns,
      row,
    });
    onOpen({
      group: gvr.group,
      version: gvr.version,
      kind: list.kind,
      namespace: namespace ?? null,
      name,
    });
  };
  if (isRefused(snapshot.status))
    return (
      <ViewStatus
        status={snapshot.status}
        what={gvr.resource}
        onRetry={onReopen}
        inline
      />
    );
  const Icon = kindIcon(gvr);
  const loading = !showsRows(snapshot.status);
  if (!loading && snapshot.total === 0)
    return (
      <EmptyState icon={Icon} density="inline" className="px-0">
        {`No ${gvr.resource} in ${whereWords(spaces, space, query.namespaces)}`}
      </EmptyState>
    );
  const rows = Math.min(Math.max(snapshot.total, loading ? 3 : 1), VISIBLE);
  return (
    <div ref={attach} className="flex flex-col gap-1.5">
      {snapshot.counts.length > 0 && (
        <p className="flex flex-wrap gap-x-3 text-xs text-support">
          {snapshot.counts.map((count) => {
            const tone = countBy
              ? cellTone(gvr, countBy, count.value)
              : undefined;
            return (
              <span key={count.value}>
                <Count value={count.count} />{" "}
                {tone ? (
                  <TonedText tone={tone}>{count.value}</TonedText>
                ) : (
                  count.value
                )}
              </span>
            );
          })}
        </p>
      )}
      <Frame style={{ height: HEADER + rows * ROW_HEIGHT + 2 }}>
        <DataGrid<Row, never>
          label={gvr.resource}
          columns={gridColumns.map((column) => ({
            ...column,
            ...(byName.get(column.id)?.rule.primary && { most }),
          }))}
          widths={{ ...widths, ...widened }}
          onResize={(column, width) => {
            states.resize(kind, id, column, width);
          }}
          sort={sort}
          ownOrder
          onSort={(next) => {
            states.setSort(kind, id, next);
          }}
          runs={gridRuns(snapshot.runs)}
          query={JSON.stringify(query)}
          item={item}
          indexOf={(id) => {
            const at = snapshot.items.indexOf(id);
            return at < 0 ? -1 : snapshot.start + at;
          }}
          onRange={onRange}
          cell={(row, column) => {
            const shown = byName.get(column.id);
            if (!shown) return undefined;
            const { tone, alarmed, finished, statusToned } = decide(row);
            return (
              <CellView
                row={row}
                column={shown}
                tone={tone}
                alarmed={alarmed}
                finished={finished}
                statusToned={statusToned}
              />
            );
          }}
          selected={selected}
          onSelect={(id) => {
            setSelected(id);
          }}
          onActivate={(_, row) => {
            open(row);
          }}
          loading={loading}
          register={register}
          flash={(id) => flash?.of(id)}
        />
      </Frame>
    </div>
  );
}
