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
import {
  useChanges,
  useClusterLine,
  useScopeKeys,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { Details } from "../Details";
import { ReleaseDetails } from "../helm/ReleaseEditor";
import { STREAM_NEEDS_CREATE, useStreamNeedsCreate } from "../exec/streamVerbs";
import {
  CAPABILITY_PREFIXES,
  CURSOR_REST_MS,
  MARKED_PREFIXES,
  type Asked,
} from "../capabilities";
import { rowState } from "../rowState";
import { cellsOf, LIST_URI, objectOf, objectOfRow } from "../selection";
import { servedAs, useResources } from "../discovery";
import { isBuiltIn } from "../kinds";
import type { ListServices } from "../services";
import { helmUri, parseListUri, type ListInput } from "../uri";
import { NotRead, ViewStatus } from "../ViewStatus";
import { kindKeys } from "./kindKeys";
import { ResourceGrid } from "./ResourceGrid";

/** Below this width the details slide over the list instead of beside it. */
const DOCK_WIDTH = 960;
/** The time a second press may take to make a double click: macOS's own default. */
const DOUBLE_CLICK_MS = 500;
/** The room the marks bar takes over the list's foot, with the space under it. */
const MARKS_ROOM = 52;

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
  const { extensions } = services;
  useChanges(extensions.changes);
  const input = useMemo(() => parseListUri(uri), [uri]);
  const resources = useResources(services.discovery, input?.space ?? "");
  const resource =
    input && resources.state === "ready"
      ? servedAs(resources.value, input.gvr)
      : undefined;
  const title = resource
    ? extensions.title(resource.gvr, resource.kind)
    : undefined;
  useEffect(() => {
    if (title) editors.setTitle(uri, title);
  }, [editors, uri, title]);
  // The store may have an extension for a kind that nothing here describes,
  // which the list then notes.
  const undescribed =
    input !== undefined &&
    extensions.current !== undefined &&
    !isBuiltIn(input.gvr) &&
    !extensions.describes(input.gvr);
  useEffect(() => {
    if (undescribed) extensions.refresh();
  }, [extensions, undescribed]);
  // It has read nothing until its grid says otherwise.
  const lined = useClusterLine("nothing");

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
  if (resources.state !== "ready" || !resource || !title)
    return lined ? <NotRead /> : <GridSkeleton />;
  return (
    <Loaded
      uri={uri}
      input={input}
      resource={resource}
      resources={resources.value}
      title={title}
      services={services}
    />
  );
}

function Loaded({
  uri,
  input,
  resource,
  resources,
  title,
  services,
}: {
  uri: string;
  input: ListInput;
  resource: Resource;
  resources: readonly Resource[];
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
  // What the selected row is: a workload's row is its object's kind.
  const subject = selected?.object
    ? (servedAs(resources, selected.gvr) ?? resource)
    : resource;
  const referenced = CAPABILITY_PREFIXES.flatMap((prefix) =>
    commands.referenced(prefix),
  );
  const capabilityKeys = JSON.stringify(referenced);
  const contexts = catalog.list;
  const streamNeedsCreate = useStreamNeedsCreate(
    services.discovery,
    input.space,
  );
  useEffect(() => {
    capabilities.ask(
      uri,
      input.space,
      subject.gvr,
      JSON.parse(object) as Asked,
      JSON.parse(capabilityKeys) as string[],
      contexts,
      CURSOR_REST_MS,
    );
  }, [
    capabilities,
    uri,
    input.space,
    subject.gvr,
    object,
    capabilityKeys,
    contexts,
  ]);
  const marks = selection.marks(uri);
  const referencedMarked = MARKED_PREFIXES.flatMap((prefix) =>
    commands.referenced(prefix),
  );
  const markedKeys = JSON.stringify(referencedMarked);
  const marked = JSON.stringify(
    [...marks].map((id) => objectOfRow(id, resource.namespaced)),
  );
  useEffect(() => {
    capabilities.askMarked(
      uri,
      input.space,
      resource.gvr,
      JSON.parse(marked) as Asked[],
      JSON.parse(markedKeys) as string[],
      contexts,
    );
  }, [
    capabilities,
    uri,
    input.space,
    resource.gvr,
    marked,
    markedKeys,
    contexts,
  ]);
  const [open, setOpen] = useState(selected?.reveal === true);
  const [revealed, setRevealed] = useState(selected);
  if (selected !== revealed) {
    setRevealed(selected);
    if (selected?.reveal) setOpen(true);
  }
  // Opens the row whose press docked the details, while its second may come.
  const [pressed, setPressed] = useState<() => void>();
  useEffect(() => {
    if (!pressed) return;
    const timer = setTimeout(() => {
      setPressed(undefined);
    }, DOUBLE_CLICK_MS);
    return () => {
      clearTimeout(timer);
    };
  }, [pressed]);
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

  useScopeKeys(wrapper, {
    [LIST_URI]: uri,
    detailsOpen: details !== undefined,
    listMarked: marks.size > 0,
    "resource.selected": selected !== undefined,
    [STREAM_NEEDS_CREATE]: streamNeedsCreate,
    ...kindKeys(subject),
    ...capabilities.values(uri, referenced),
    ...rowState(subject, selected && cellsOf(selected)),
    "marked.group": resource.gvr.group,
    "marked.kind": resource.kind,
    "marked.statusServed": resource.subresources.includes("status"),
    ...capabilities.marked(uri, referencedMarked),
  });
  useEffect(() => {
    if (!wrapper) return;
    return lists.register(wrapper, {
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
  }, [wrapper, lists, states, uri, open]);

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
          resources={resources}
          title={title}
          services={services}
          details={details}
          docking={pressed !== undefined}
          endRoom={marks.size > 0 ? MARKS_ROOM : 0}
          onActivate={(openRow) => {
            if (!open) setPressed(() => openRow);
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
            onSecondPress={pressed}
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
            onSecondPress={pressed}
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
