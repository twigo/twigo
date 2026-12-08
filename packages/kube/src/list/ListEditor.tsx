import {
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
  useSyncExternalStore,
} from "react";
import { CircleAlert } from "lucide-react";
import { isHelmList, type Resource } from "@twigo/protocol";
import { ActionBar, EmptyState, GridSkeleton, useWidth } from "@twigo/ui";
import { useChanges, useWorkbench, type EditorProps } from "@twigo/workbench";
import { Details } from "../Details";
import { ReleaseDetails } from "../helm/ReleaseEditor";
import { canShell } from "../exec/kinds";
import { canForward } from "../forward/kinds";
import {
  CAPABILITY_PREFIXES,
  CURSOR_REST_MS,
  MARKED_DELETE,
  type Asked,
} from "../capabilities";
import { logsKind } from "../logs/entries";
import { rowState } from "../rowState";
import { cellsOf, LIST_URI, objectOf, objectOfRow } from "../selection";
import { servedAs, useResources } from "../discovery";
import { pluralTitle } from "../kinds";
import type { ListServices } from "../services";
import { helmUri, parseListUri, type ListInput } from "../uri";
import { ViewStatus } from "../ViewStatus";
import { ResourceGrid } from "./ResourceGrid";

/** Below this width the details slide over the list instead of beside it. */
const DOCK_WIDTH = 960;

/**
 * A `list` editor (ARCHITECTURE 4.3, 4.4). Without `ns` in its URI
 * it follows the space's namespace scope. An opened row's details stand
 * beside the list, which gives up columns as it narrows, or slide over it
 * in a narrow editor; marked rows get a bar of what can be done to them.
 */
export function ListEditor({
  uri,
  services,
}: EditorProps & { services: ListServices }) {
  const { editors } = useWorkbench();
  const input = useMemo(() => parseListUri(uri), [uri]);
  const resources = useResources(services.discovery, input?.space ?? "");
  const resource =
    input && resources.state === "ready"
      ? servedAs(resources.value, input.gvr)
      : undefined;
  const title = resource
    ? pluralTitle(resource.kind, resource.gvr.resource)
    : undefined;
  useEffect(() => {
    if (title) editors.setTitle(uri, title);
  }, [editors, uri, title]);

  if (!input) return null;
  const { group, resource: plural } = input.gvr;
  const named = group ? `${plural}.${group}` : plural;
  if (resources.state === "failed") {
    return (
      <ViewStatus
        status={{ state: "error", error: resources.error }}
        what={named}
      />
    );
  }
  if (resources.state === "ready" && !resource) {
    return (
      <EmptyState
        icon={CircleAlert}
        title={`The cluster does not serve ${named}`}
        className="h-full"
      />
    );
  }
  if (!resource || !title) return <GridSkeleton />;
  return (
    <Loaded
      uri={uri}
      input={input}
      resource={resource}
      title={title}
      services={services}
    />
  );
}

function Loaded({
  uri,
  input,
  resource,
  title,
  services,
}: {
  uri: string;
  input: ListInput;
  resource: Resource;
  title: string;
  services: ListServices;
}) {
  const workbench = useWorkbench();
  const { keys, lists, editors, menus, commands, catalog } = workbench;
  const { selection, states, capabilities } = services;
  useChanges(selection.changes);
  useChanges(menus.changes);
  useChanges(keys.changes);
  useChanges(capabilities.changes);
  useChanges(commands.changes);
  useChanges(catalog.changes);
  const selected = selection.get(uri);
  const object = JSON.stringify(selected ? objectOf(selected) : {});
  const referenced = CAPABILITY_PREFIXES.flatMap((prefix) =>
    commands.referenced(prefix),
  );
  const capabilityKeys = JSON.stringify(referenced);
  const contexts = catalog.list;
  useEffect(() => {
    capabilities.ask(
      uri,
      input.space,
      resource.gvr,
      JSON.parse(object) as Asked,
      JSON.parse(capabilityKeys) as string[],
      contexts,
      CURSOR_REST_MS,
    );
  }, [
    capabilities,
    uri,
    input.space,
    resource.gvr,
    object,
    capabilityKeys,
    contexts,
  ]);
  const marks = selection.marks(uri);
  const marked = JSON.stringify(
    [...marks].map((id) => objectOfRow(id, resource.namespaced)),
  );
  useEffect(() => {
    const objects = JSON.parse(marked) as Asked[];
    capabilities.askMarked(uri, input.space, resource.gvr, objects, contexts);
  }, [capabilities, uri, input.space, resource.gvr, marked, contexts]);
  const allowed = capabilities.values(uri, referenced);
  const scoped = JSON.stringify({
    ...allowed,
    ...rowState(resource, selected && cellsOf(selected)),
    [MARKED_DELETE]: capabilities.marked(uri),
  });
  const [open, setOpen] = useState(selected?.reveal === true);
  const [revealed, setRevealed] = useState(selected);
  if (selected !== revealed) {
    setRevealed(selected);
    if (selected?.reveal) setOpen(true);
  }
  const [wrapper, setWrapper] = useState<HTMLDivElement | null>(null);
  const width = useWidth(wrapper);
  const docked = width >= DOCK_WIDTH;
  const [column, setColumn] = useState<HTMLDivElement | null>(null);
  const listWidth = useWidth(column);
  const details =
    !open || selected === undefined ? undefined : docked ? "beside" : "over";
  const beside = details === "beside";
  const stripMin = useSyncExternalStore(states.strip.subscribe, () =>
    beside ? states.stripMin(uri) : 0,
  );
  const inspector = beside && listWidth > 0 ? width - listWidth : 0;
  // Read as the details dock, since the observers report a frame later and
  // the strip's actions would end past the list's edge until then.
  useLayoutEffect(() => {
    if (beside && wrapper && column)
      states.setInspector(uri, wrapper.clientWidth - column.clientWidth);
  }, [beside, wrapper, column, states, uri]);
  useEffect(() => {
    states.setInspector(uri, inspector);
  }, [states, uri, inspector]);
  useEffect(
    () => () => {
      states.setInspector(uri, 0);
    },
    [states, uri],
  );

  useEffect(() => {
    if (!wrapper) return;
    const scope = keys.scope(wrapper);
    scope.set(LIST_URI, uri);
    scope.set("detailsOpen", open);
    scope.set("listMarked", marks.size > 0);
    scope.set("resource.selected", selected !== undefined);
    scope.set("resource.logs", logsKind(input.gvr) !== undefined);
    scope.set("resource.shell", canShell(input.gvr));
    scope.set("resource.forward", canForward(input.gvr));
    scope.set("resource.group", resource.gvr.group);
    scope.set("resource.kind", resource.kind);
    scope.set("resource.namespaced", resource.namespaced);
    scope.set("resource.scalable", resource.subresources.includes("scale"));
    for (const [key, value] of Object.entries(
      JSON.parse(scoped) as Record<string, boolean>,
    ))
      scope.set(key, value);
    const unregister = lists.register(wrapper, {
      filter: () => {
        states.focus(uri);
      },
      close: () => {
        setOpen(false);
      },
      peek: () => {
        setOpen(!open);
      },
    });
    return () => {
      unregister();
      scope.dispose();
    };
  }, [
    wrapper,
    keys,
    lists,
    states,
    uri,
    open,
    marks.size,
    selected,
    input.gvr,
    resource,
    scoped,
  ]);

  return (
    <div
      ref={setWrapper}
      tabIndex={-1}
      className="relative flex h-full overflow-hidden outline-none"
    >
      <div
        ref={setColumn}
        style={beside ? { minWidth: stripMin } : undefined}
        className="relative h-full min-w-0 flex-1"
      >
        <ResourceGrid
          uri={uri}
          input={input}
          resource={resource}
          title={title}
          services={services}
          details={details}
          onActivate={() => {
            setOpen(true);
          }}
        />
        {marks.size > 0 && (
          <div className="absolute bottom-3 left-1/2 z-[5] -translate-x-1/2">
            <ActionBar
              actions={workbench.actions(
                "resource/marked",
                keys.lookup(wrapper),
              )}
            >
              <span className="px-2 tabular-nums">
                <span className="font-semibold">
                  {marks.size.toLocaleString("en")}
                </span>{" "}
                marked
              </span>
            </ActionBar>
          </div>
        )}
      </div>
      {open &&
        selected &&
        (isHelmList(input.gvr) ? (
          <ReleaseDetails
            uri={uri}
            release={{
              space: input.space,
              namespace: objectOf(selected).namespace ?? "",
              name: objectOf(selected).name,
            }}
            services={services}
            docked={docked}
            onOpen={(release) => {
              editors.pin(uri);
              editors.open(helmUri(release));
            }}
            onClose={() => {
              setOpen(false);
            }}
          />
        ) : (
          <Details
            uri={uri}
            selected={selected}
            space={input.space}
            services={services}
            docked={docked}
            onOpen={(object) => {
              editors.pin(uri);
              editors.open(object);
            }}
            onClose={() => {
              setOpen(false);
            }}
          />
        ))}
    </div>
  );
}
