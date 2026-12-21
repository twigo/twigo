import { useCallback } from "react";
import { ArrowLeftRight } from "lucide-react";
import type { Forward } from "@twigo/protocol";
import {
  DataGrid,
  EmptyState,
  StatusDot,
  type GridColumn,
  type GridItem,
  type ListController,
} from "@twigo/ui";
import {
  useChanges,
  useListRegistration,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { KindIcon } from "../KindIcon";
import { whereWords } from "../list/scope";
import { parseForwardsUri } from "../uri";
import { forwardKeys, withForward } from "./keys";
import type { Forwards } from "./service";
import { addressOf, portWords, stateOf } from "./words";

const COLUMNS: readonly GridColumn[] = [
  { id: "name", title: "Name", width: 240, grow: true },
  { id: "namespace", title: "Namespace", width: 140 },
  { id: "port", title: "Port", width: 110 },
  { id: "address", title: "On this machine", width: 160 },
  { id: "status", title: "Status", width: 220 },
];

function Cell({ forward, column }: { forward: Forward; column: string }) {
  switch (column) {
    case "name":
      return (
        <span className="inline-flex max-w-full min-w-0 items-center gap-2 align-top">
          <span role="img" aria-label={forward.kind} className="flex shrink-0">
            <KindIcon
              gvr={forward.target.gvr}
              className="size-4 text-support"
            />
          </span>{" "}
          <span className="truncate">{forward.target.name}</span>
        </span>
      );
    case "namespace":
      return <span className="text-support">{forward.target.namespace}</span>;
    case "port":
      return portWords(forward);
    case "address":
      return addressOf(forward);
    default: {
      const { label, tone, pulse, hollow, detail } = stateOf(forward);
      return (
        <span className="inline-flex max-w-full min-w-0 items-center gap-1.5 align-top">
          <StatusDot tone={tone} pulse={pulse} hollow={hollow} />
          <span className="shrink-0">{label}</span>
          {detail !== undefined && (
            <>
              {" "}
              <span className="truncate text-support">{detail}</span>
            </>
          )}
        </span>
      );
    }
  }
}

/**
 * The Port forwards page (ARCHITECTURE 4.1, 4.6): the space's forwards in a
 * grid driven by the list service. A click selects a row, a double click and
 * Enter open its forward's tab beside the page, and its menu and keys act on
 * the selected row.
 */
export function ForwardsView({
  uri,
  forwards,
}: EditorProps & { forwards: Forwards }) {
  const space = parseForwardsUri(uri)?.space;
  return space === undefined ? null : (
    <ForwardsGrid uri={uri} space={space} forwards={forwards} />
  );
}

function ForwardsGrid({
  uri,
  space,
  forwards,
}: EditorProps & { space: string; forwards: Forwards }) {
  const workbench = useWorkbench();
  const { editors, keys, menus, spaces } = workbench;
  useChanges(forwards.changes);
  useChanges(menus.changes);
  useChanges(keys.changes);
  const rows = forwards.ofSpace(space);
  const selectedId = forwards.selected(space);
  const selected =
    selectedId === undefined ? undefined : forwards.get(selectedId);
  const registerList = useListRegistration({
    forwardsFocus: true,
    ...(selected && forwardKeys(selected)),
  });
  const register = useCallback(
    (element: HTMLElement, controller: ListController) => {
      const unregister = registerList(element, controller);
      const unfocus = editors.focus.register(uri, element);
      return () => {
        unfocus();
        unregister();
      };
    },
    [registerList, editors, uri],
  );

  const item = (index: number): GridItem<Forward, never> | undefined => {
    const forward = rows[index];
    if (!forward) return undefined;
    const { tone } = stateOf(forward);
    return {
      type: "row",
      id: String(forward.id),
      data: forward,
      ...((tone === "error" || tone === "warn") && { tone }),
    };
  };
  const onRange = useCallback(() => undefined, []);
  const lookup =
    selected &&
    keys.overlay(withForward(keys, selected), { forwardsFocus: true });

  return (
    <DataGrid<Forward, never>
      label="Port forwards"
      columns={COLUMNS}
      length={rows.length}
      query={space}
      item={item}
      indexOf={(id) => rows.findIndex((forward) => String(forward.id) === id)}
      onRange={onRange}
      cell={(forward, column) => <Cell forward={forward} column={column.id} />}
      selected={selectedId === undefined ? undefined : String(selectedId)}
      onSelect={(_, forward) => {
        forwards.select(space, forward.id);
      }}
      onActivate={() => undefined}
      onOpen={(_, forward) => {
        void workbench.commands.execute(
          "k8s.forward.openTab",
          keys.overlay(withForward(keys, forward), { forwardsFocus: true }),
        );
      }}
      menu={workbench.actions("forward/context", lookup ?? keys.lookup(null))}
      loading={!forwards.loaded}
      empty={
        <EmptyState
          icon={ArrowLeftRight}
          title={`No port forwards in ${whereWords(spaces, space, [])}`}
          className="py-16"
        >
          <p>
            Select a pod, a Service or a workload and press f to forward a port
            of it to this machine.
          </p>
        </EmptyState>
      }
      register={register}
    />
  );
}
