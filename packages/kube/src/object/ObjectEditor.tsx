import { useEffect, useMemo, useRef, useState } from "react";
import { Copy } from "lucide-react";
import type { ObjectRef } from "@twigo/protocol";
import {
  ActionRow,
  EmptyState,
  FullActionRow,
  IconButton,
  useClientWidth,
} from "@twigo/ui";
import {
  useChanges,
  useClusterLine,
  useScopeKeys,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import {
  CAPABILITY_PREFIXES,
  type Asked,
  type Capabilities,
} from "../capabilities";
import { heldBy, lostBy, useLost, type Connections } from "../connection";
import {
  hasStatusSubresource,
  servedAs,
  useResources,
  type Discovery,
} from "../discovery";
import type { EditServices } from "../edit/services";
import { markKeys } from "../rollout/keys";
import { RevisionHistory } from "../rollout/RevisionHistory";
import type { RevisionMarks } from "../rollout/marks";
import { YamlTab } from "../edit/YamlTab";
import { canShell } from "../exec/kinds";
import { STREAM_NEEDS_CREATE, useStreamNeedsCreate } from "../exec/streamVerbs";
import { canForward } from "../forward/kinds";
import { logsKind } from "../logs/entries";
import { replicasOf, type Subject } from "../verbs";
import { offeredKey, rowActions } from "../extensions/actions";
import { rowState } from "../rowState";
import { parseObjectUri } from "../uri";
import { useVisible } from "../useVisible";
import type { ObjectProblem } from "../viewProblem";
import { useReopen } from "../useReopen";
import { ObjectContent } from "./ObjectContent";
import { ObjectHeader } from "./ObjectHeader";
import { noContainerRuns } from "./noContainerRuns";
import { ObjectViews } from "./ObjectViews";
import { TreeTab } from "./tree/TreeTab";
import type { TreeStates } from "./tree/states";
import { FULL_PAGE, useHeld } from "./pageStage";
import { PropertyColumns } from "./propertyColumns";
import type { OverviewStates } from "./overviewStates";
import {
  OBJECT_FILTERED,
  OBJECT_SUBJECT,
  OBJECT_URI,
  useFiltered,
  type PageStates,
} from "./pageStates";
import { objectTabs, type ObjectTabs } from "./tabs";
import { useSecretReveal } from "./reveal";
import { hasUsage } from "./figures";
import { objectQuery, refResource, refUri, useObject } from "./useObject";
import { printedOf, useHeader } from "./useHeader";
import { foundTone } from "./verdict";
import { Vitals } from "./Vitals";

/**
 * An `object` editor (ARCHITECTURE 4.3): one object, live, as its Overview,
 * its YAML, its events and its tree, under the same header as the
 * inspector's, whose commands act on this object; Rust always follows its
 * Overview, which holds its events, so that they are watched on every view and
 * the batch's own part of them goes only while the Events view is shown, its
 * tree only while the Tree view is shown, its manifest while the
 * YAML view is shown or an edit is held, and its usage, for a kind that has
 * one, while the Overview is shown in a visible window.
 */
export function ObjectEditor(props: ObjectEditorProps) {
  const [key, reopen] = useReopen();
  return <ObjectPage key={key} {...props} onReopen={reopen} />;
}

type ObjectEditorProps = EditorProps & {
  discovery: Discovery;
  connections: Connections;
  overviews: OverviewStates;
  pages: PageStates;
  trees: TreeStates;
  tabs: ObjectTabs;
  edits: EditServices;
  marks: RevisionMarks;
  capabilities: Capabilities;
  /** What the person chose in the full page's sections, apart from the inspector's. */
  fullPages: OverviewStates;
};

function ObjectPage({
  uri,
  discovery,
  connections,
  overviews,
  pages,
  trees,
  tabs,
  edits,
  marks,
  capabilities,
  fullPages,
  onReopen,
}: ObjectEditorProps & { onReopen: () => void }) {
  const workbench = useWorkbench();
  const {
    backend,
    frames,
    editors,
    commands,
    keys,
    menus,
    catalog,
    spaces,
    colors,
  } = workbench;
  const input = useMemo(() => parseObjectUri(uri), [uri]);
  const resources = useResources(discovery, input?.space ?? "");
  useChanges(tabs.changes);
  useChanges(marks.changes);
  useChanges(edits.copies.changes);
  useChanges(menus.changes);
  useChanges(keys.changes);
  useChanges(commands.changes);
  useChanges(capabilities.changes);
  useChanges(catalog.changes);
  useChanges(spaces.changes);
  useChanges(colors.changes);
  const tab = tabs.get(uri);
  const visible = useVisible();
  const query = input && objectQuery(input, resources);
  // An edit holds the object's text until it is applied, and an applied one
  // until the object shows it, so the object is followed for what changes
  // under it, whichever view is shown.
  const editing =
    edits.copies.get(uri) !== undefined || edits.copies.held(uri) !== undefined;
  const [element, setElement] = useState<HTMLDivElement | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const target = scroller.current;
    // The YAML view is the target on its own tab.
    if (tab === "yaml" || !target) return;
    return editors.focus.register(uri, target);
  }, [editors, uri, tab]);
  const wide = useHeld(useClientWidth(element), FULL_PAGE);
  const asked =
    tab === "overview" && visible && input !== undefined && hasUsage(input.gvr);
  const { snapshot, values, id } = useObject(
    backend,
    frames,
    query,
    {
      overview: true,
      manifest: tab === "yaml" || editing,
      events: tab === "events",
      tree: tab === "tree",
      usage: asked,
      history: tab === "history",
    },
    visible,
  );
  const holds = heldBy(snapshot.status);
  useLost(
    connections,
    input?.space ?? "",
    visible && input ? lostBy(snapshot.status, input.gvr) : undefined,
    visible && holds === "live",
  );
  useClusterLine(holds);
  const reveal = useSecretReveal(id);
  const page = tab === "overview";
  const filtered = useFiltered(pages, uri) && page;
  const known =
    resources.state === "ready" && input
      ? servedAs(resources.value, input.gvr)
      : undefined;
  const header = snapshot.overview?.header;
  const printed = printedOf(header);
  const referenced = CAPABILITY_PREFIXES.flatMap((prefix) =>
    commands.referenced(prefix),
  );
  const object = JSON.stringify({
    namespace: input?.namespace,
    name: input?.name,
  });
  const keysAsked = JSON.stringify(referenced);
  const contexts = catalog.list;
  const streamNeedsCreate = useStreamNeedsCreate(discovery, input?.space);
  useEffect(() => {
    if (input)
      capabilities.ask(
        uri,
        input.space,
        input.gvr,
        JSON.parse(object) as Asked,
        JSON.parse(keysAsked) as string[],
        contexts,
      );
  }, [capabilities, uri, input, object, keysAsked, contexts]);
  const replicas = replicasOf(printed);
  const subject: Subject | undefined = input &&
    known && {
      space: input.space,
      gvr: input.gvr,
      kind: known.kind,
      namespaced: known.namespaced,
      ...(input.namespace !== undefined && { namespace: input.namespace }),
      name: input.name,
      ...(replicas !== undefined && { replicas }),
    };
  const named = subject && JSON.stringify(subject);
  const held =
    tab === "history"
      ? marks.listed(uri, snapshot.history?.revisions ?? []).length
      : 0;
  useScopeKeys(
    element,
    input
      ? {
          pageFocus: page,
          [OBJECT_URI]: page ? uri : undefined,
          [OBJECT_FILTERED]: filtered,
          [OBJECT_SUBJECT]: named,
          ...markKeys(uri, held),
          "resource.selected": named !== undefined,
          "resource.logs": logsKind(input.gvr) !== undefined,
          "resource.shell": canShell(input.gvr),
          "resource.forward": canForward(input.gvr),
          [STREAM_NEEDS_CREATE]: streamNeedsCreate,
          "resource.group": input.gvr.group,
          "resource.namespaced": known?.namespaced ?? false,
          "resource.scalable": known?.subresources.includes("scale") ?? false,
          "resource.statusServed":
            known?.subresources.includes("status") ?? false,
          "resource.kind": known?.kind ?? "",
          ...capabilities.values(uri, referenced),
          ...(known && rowState(known, header && printed)),
          "resource.noContainerRuns": noContainerRuns(snapshot.overview),
          "resource.actions": offeredKey(header?.actions),
        }
      : {},
  );
  const statusLocked = hasStatusSubresource(resources, input?.gvr);
  const manifest = snapshot.manifest;
  useEffect(() => {
    if (manifest !== undefined) edits.copies.see(uri, manifest, statusLocked);
  }, [edits.copies, uri, manifest, statusLocked]);
  const { verdict, strip, line } = useHeader({
    gvr: input?.gvr,
    header,
    found: foundTone(snapshot.overview),
    usage: snapshot.usage,
  });
  if (!input) return <EmptyState title="Not an object">{uri}</EmptyState>;
  const opened = edits.copies.get(uri)?.base;
  const open = (target: ObjectRef) => {
    if (resources.state !== "ready") return;
    const next = refUri(input.space, resources.value, target);
    if (!next) return;
    editors.pin(uri);
    editors.open(next);
  };
  const lookup = keys.lookup(element);
  const owner = header?.owner ?? undefined;
  const space = spaces.list.find((each) => each.id === input.space);
  const color = space && colors.ofSpace(space);
  const resource = `${input.gvr.group}/${input.gvr.resource}`;
  const states = wide ? fullPages : overviews;
  const actions =
    subject && workbench.actions("resource/details", lookup, subject);
  return (
    <div
      ref={setElement}
      role="region"
      aria-label={`${known?.kind ?? input.gvr.resource} ${input.name}`}
      tabIndex={-1}
      className="flex h-full min-h-0 flex-col bg-editor outline-none"
    >
      <ObjectHeader
        object={uri}
        gvr={input.gvr}
        kind={known?.kind ?? input.gvr.resource}
        name={input.name}
        generated={header?.generated ?? null}
        controls={
          <IconButton
            icon={Copy}
            label="Copy Name"
            onClick={() => {
              void commands.execute("k8s.resource.copyName", lookup, subject);
            }}
          />
        }
        {...(wide &&
          space && { space: { name: space.contexts.join(" + "), color } })}
        namespace={input.namespace}
        owner={
          owner && {
            target: owner,
            gvr:
              resources.state === "ready"
                ? refResource(resources.value, owner)?.gvr
                : undefined,
          }
        }
        node={header?.node ?? undefined}
        created={header?.created ?? undefined}
        verdict={verdict}
        sentence={header?.sentence ?? []}
        verdictLine={line}
        onOpen={open}
        actions={
          subject &&
          actions &&
          (wide ? (
            <FullActionRow
              label={`${subject.kind} actions`}
              actions={actions}
            />
          ) : (
            <ActionRow label={`${subject.kind} actions`} actions={actions} />
          ))
        }
      />
      <div className="flex min-h-0 min-w-0 flex-1 flex-col">
        <ObjectViews
          tab={tab}
          tabs={objectTabs(input.gvr)}
          snapshot={snapshot}
          onChange={(next) => {
            tabs.set(uri, next);
          }}
          pages={pages}
          onLeave={() => scroller.current?.focus()}
          uri={uri}
          kind={known?.kind ?? "object"}
        />
        {page && <Vitals cells={strip} verdict={verdict} />}
        <div className="min-h-0 flex-1">
          <PropertyColumns.Provider value={wide ? 2 : 1}>
            <ObjectContent
              tab={tab}
              space={input.space}
              states={states}
              kind={resource}
              pages={pages}
              scroller={scroller}
              uri={uri}
              object={`${input.namespace ?? ""}/${input.name}`}
              address={uri}
              snapshot={snapshot}
              values={values}
              reveal={reveal}
              rowActions={(offered) =>
                rowActions(workbench, lookup, input.gvr, offered)
              }
              tree={(tree) => (
                <TreeTab
                  as="canvas"
                  tree={tree}
                  self={{
                    group: input.gvr.group,
                    version: input.gvr.version,
                    kind: known?.kind ?? input.gvr.resource,
                    namespace: input.namespace ?? null,
                    name: input.name,
                  }}
                  uri={uri}
                  states={trees}
                  resources={resources.state === "ready" ? resources.value : []}
                  onOpen={open}
                />
              )}
              onOpen={open}
              onEvents={() => {
                tabs.set(uri, "events");
              }}
              onReopen={onReopen}
              fullPage={wide}
              history={(history) => (
                <RevisionHistory
                  editor={uri}
                  owner={uri}
                  history={history}
                  marks={marks}
                  onReopen={onReopen}
                />
              )}
              yaml={(json) => (
                <YamlTab
                  edits={edits}
                  uri={uri}
                  space={input.space}
                  json={json}
                  statusLocked={statusLocked}
                />
              )}
              {...(opened !== undefined && {
                kept: (problem: ObjectProblem | undefined) => (
                  <YamlTab
                    edits={edits}
                    uri={uri}
                    space={input.space}
                    json={opened}
                    statusLocked={statusLocked}
                    away
                    problem={problem}
                    onReopen={onReopen}
                  />
                ),
              })}
              {...(input.namespace !== undefined && {
                onLogs: (choice) => {
                  void commands.execute("k8s.logs.open", keys.lookup(null), {
                    space: input.space,
                    gvr: input.gvr,
                    namespace: input.namespace,
                    name: input.name,
                    ...choice,
                  });
                },
              })}
            />
          </PropertyColumns.Provider>
        </div>
      </div>
    </div>
  );
}
