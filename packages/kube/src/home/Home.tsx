import { useCallback, useMemo, type ReactNode } from "react";
import {
  type Attention,
  type ObjectRef,
  type Resource,
  type RowHealth,
} from "@twigo/protocol";
import {
  Count,
  KeyHints,
  StatTile,
  type KeyHint,
  type StatSegment,
} from "@twigo/ui";
import {
  ErrorMessage,
  heldBetween,
  INTERNAL_ERROR,
  isClusterFailure,
  isInternalError,
  SpaceTile,
  useChanges,
  useClusterLine,
  useEditorShown,
  useFocusTarget,
  useWorkbench,
  type EditorProps,
  type Holds,
} from "@twigo/workbench";
import { byHealth, HEALTH_COLUMN, type Health } from "../columns";
import { heldBy, lostBy } from "../connection";
import { useClusterVersion, useResources, type Loaded } from "../discovery";
import { DEPLOYMENTS, EVENTS, NODES, PODS } from "../kinds";
import type { ListServices } from "../services";
import { recentRow } from "../quickaccess";
import { StoppedActions } from "../StoppedActions";
import { useReopen } from "../useReopen";
import { listUri, parseHomeUri } from "../uri";
import { refUri } from "../object/useObject";
import { statusesOf, unit } from "./attention";
import { NeedsAttention } from "./NeedsAttention";
import { useAttention } from "./useAttention";
import { useTally, type Tally } from "./useTally";
import { WhatChanged } from "./WhatChanged";

/**
 * A space's home, the first tab of its editor area: the cluster's counts,
 * each opening its list filtered, what needs attention, and the keys that
 * open things. Rust counts every list, and none sends rows, only while the
 * tab shows: dockview keeps a tab's content mounted behind another tab.
 */
export function Home({
  uri,
  services,
}: EditorProps & { services: ListServices }) {
  const shown = useEditorShown();
  const [key, reopen] = useReopen();
  const space = parseHomeUri(uri)?.space;
  if (!shown || space === undefined) return null;
  return (
    <HomeCounts
      key={key}
      uri={uri}
      space={space}
      services={services}
      onReopen={reopen}
    />
  );
}

function HomeCounts({
  uri,
  space: id,
  services,
  onReopen,
}: EditorProps & {
  space: string;
  services: ListServices;
  onReopen: () => void;
}) {
  const { spaces, editors } = useWorkbench();
  useChanges(spaces.changes);
  const [, root] = useFocusTarget(uri);
  const space = spaces.list.find((candidate) => candidate.id === id);
  const { connections, discovery } = services;
  const resources = useResources(discovery, id);
  const scope = spaces.state(id).namespaces;
  const nodes = useTally(
    connections,
    id,
    resources,
    NODES,
    HEALTH_COLUMN,
    scope,
  );
  // Grouped by health, so that the waiting pods' Statuses can be named.
  const pods = useTally(
    connections,
    id,
    resources,
    PODS,
    "Status",
    scope,
    HEALTH_COLUMN,
  );
  const deployments = useTally(
    connections,
    id,
    resources,
    DEPLOYMENTS,
    HEALTH_COLUMN,
    scope,
  );
  const events = useTally(
    connections,
    id,
    resources,
    EVENTS,
    HEALTH_COLUMN,
    scope,
  );
  const attention = useAttention(id, scope);
  const version = useClusterVersion(discovery, id)?.gitVersion;
  const read = heldBetween([
    ...[nodes, pods, deployments, events].map(tallied),
    heldBy(attention.status),
    written(attention),
  ]);
  const unread = useClusterLine(read) && read === "nothing";

  const open = (
    tally: Tally,
    filter: { health?: Health; text?: string } = {},
  ) => {
    if (tally.state !== "counted") return undefined;
    const { gvr } = tally.resource;
    return () => {
      editors.open(listUri({ space: id, gvr, ...filter }));
    };
  };
  const notReady = healthOf(nodes)?.error ?? 0;
  const podsIn = (health: RowHealth) =>
    pods.state === "counted" ? pods.groups.get(health) : undefined;
  const failing = podsIn("failing")?.rows ?? 0;
  const pending = podsIn("pending")?.rows ?? 0;
  const deployed = healthOf(deployments);
  const failingDeployments = deployed?.error ?? 0;
  const pendingDeployments = deployed?.warn ?? 0;
  const warnings = healthOf(events)?.warn ?? 0;

  const show = useCallback(
    (target: ObjectRef) => {
      if (resources.state !== "ready") return;
      const uri = refUri(id, resources.value, target);
      if (uri) editors.open(uri);
    },
    [resources, id, editors],
  );
  const nodesResource = nodes.state === "counted" ? nodes.resource : undefined;
  const nodesNotReady = useMemo(
    () =>
      nodesResource && {
        count: notReady,
        show: () => {
          editors.open(
            listUri({ space: id, gvr: nodesResource.gvr, health: "error" }),
          );
        },
      },
    [nodesResource, notReady, editors, id],
  );
  const podsResource = pods.state === "counted" ? pods.resource : undefined;
  const waitingStatuses =
    pods.state === "counted"
      ? statusesOf(podsIn("pending")?.counts ?? [])
      : undefined;
  const podsWaiting = useMemo(
    () =>
      podsResource && waitingStatuses !== undefined
        ? {
            count: pending,
            statuses: waitingStatuses,
            show: () => {
              editors.open(
                listUri({ space: id, gvr: podsResource.gvr, health: "warn" }),
              );
            },
          }
        : undefined,
    [podsResource, waitingStatuses, pending, editors, id],
  );
  if (!space) return null;

  return (
    <div
      ref={root}
      tabIndex={-1}
      className="@container h-full overflow-auto bg-editor outline-none"
    >
      <div className="grid max-w-[1000px] gap-[18px] px-7 py-[22px]">
        <header className="grid gap-1">
          <div className="flex items-center gap-2">
            <SpaceTile space={space} className="size-7" />
            <h1 className="truncate text-lg font-semibold">{space.name}</h1>
          </div>
          <p className="text-xs text-support">
            {[
              version && `Kubernetes ${version}`,
              nodes.state === "counted" &&
                `${nodes.total.toLocaleString("en")} ${unit(nodes.total, "node", "nodes")}`,
            ]
              .filter(Boolean)
              .join(" · ")}
          </p>
        </header>
        {!unread && (
          <section
            aria-label="Counts"
            className="grid grid-cols-2 gap-2.5 @3xl:grid-cols-4"
          >
            <Tile
              label="Nodes"
              onReopen={onReopen}
              tally={nodes}
              onOpen={open(nodes, notReady > 0 ? { health: "error" } : {})}
            >
              {notReady > 0 ? (
                <>
                  <Count value={notReady} tone="error" /> not ready
                </>
              ) : (
                <span className="text-support">All ready</span>
              )}
            </Tile>
            <Tile
              label="Pods"
              onReopen={onReopen}
              tally={pods}
              segments={[
                { tone: "error", value: failing },
                { tone: "warn", value: pending },
              ]}
              onOpen={open(
                pods,
                failing > 0
                  ? { health: "error" }
                  : pending > 0
                    ? { health: "warn" }
                    : {},
              )}
            >
              {failing + pending > 0 ? (
                <Unwell failing={failing} pending={pending} />
              ) : (
                <span className="text-support">None failing or pending</span>
              )}
            </Tile>
            <Tile
              label="Deployments"
              onReopen={onReopen}
              tally={deployments}
              onOpen={open(
                deployments,
                failingDeployments > 0
                  ? { health: "error" }
                  : pendingDeployments > 0
                    ? { health: "warn" }
                    : {},
              )}
            >
              {failingDeployments + pendingDeployments > 0 ? (
                <Unwell
                  failing={failingDeployments}
                  pending={pendingDeployments}
                />
              ) : (
                <span className="text-support">All ready</span>
              )}
            </Tile>
            <Tile
              label="Warning events"
              onReopen={onReopen}
              tally={events}
              value={warnings}
              onOpen={open(events, warnings > 0 ? { health: "warn" } : {})}
            >
              {events.state === "counted" && (
                <span className="text-support">
                  of <Count value={events.total} />{" "}
                  {unit(events.total, "event", "events")}
                </span>
              )}
            </Tile>
          </section>
        )}
        <div className="grid items-start gap-6 @3xl:grid-cols-[1.6fr_1fr]">
          {!unread && (
            <NeedsAttention
              attention={attention}
              nodes={nodesNotReady}
              waiting={podsWaiting}
              onShow={show}
            />
          )}
          <aside className="grid gap-2">
            <Recent
              space={id}
              resources={resources}
              extensions={services.extensions}
            />
            <h2 className="text-2xs font-semibold text-support">Keys</h2>
            <Keys />
          </aside>
        </div>
        {!unread && <WhatChanged changes={attention.changes} />}
      </div>
    </div>
  );
}

/** `3 failing · 2 pending`, each count in its own tone. */
function Unwell({ failing, pending }: { failing: number; pending: number }) {
  return (
    <>
      <Count value={failing} tone={failing > 0 ? "error" : "quiet"} /> failing{" "}
      <span className="text-support">·</span>{" "}
      <Count value={pending} tone={pending > 0 ? "warn" : "quiet"} /> pending
    </>
  );
}

function tallied(tally: Tally): Holds {
  if (tally.state !== "counted") return "nothing";
  return tally.stale ? "kept" : "live";
}

/** "What changed" is listed now and then, not watched: its writes are kept once the item's own reads are lost, or a list of them failed for the cluster. */
function written({ changes, status }: Attention): Holds {
  if (changes.state !== "read") return "nothing";
  const cut =
    lostBy(status, DEPLOYMENTS) !== undefined ||
    (changes.refused !== null && isClusterFailure(changes.refused.code));
  return cut ? "kept" : "live";
}

function healthOf(tally: Tally) {
  return tally.state === "counted" ? byHealth(tally.counts) : undefined;
}

/** A count as a tile: loading, missing with why, or counted. */
function Tile({
  label,
  tally,
  value,
  segments,
  onOpen,
  onReopen,
  children,
}: {
  label: string;
  tally: Tally;
  /** What the tile counts, when not the list's rows. */
  value?: number;
  segments?: readonly StatSegment[];
  onOpen: (() => void) | undefined;
  onReopen: () => void;
  children: ReactNode;
}) {
  const lined = useClusterLine();
  if (tally.state === "missing") {
    // The line over the home says what keeps every request from the cluster.
    if (lined && tally.error && isClusterFailure(tally.error.code))
      return <StatTile label={label} value={undefined} />;
    const stopped = tally.error !== undefined && isInternalError(tally.error);
    return (
      <StatTile label={label} value={undefined}>
        <span className="text-support">
          {tally.error ? (
            <ErrorMessage
              error={tally.error}
              message={
                stopped ? `${INTERNAL_ERROR.title}. ${tally.why}` : tally.why
              }
            />
          ) : (
            tally.why
          )}
        </span>
        {stopped && <StoppedActions onReopen={onReopen} />}
      </StatTile>
    );
  }
  return (
    <StatTile
      label={label}
      value={tally.state === "counted" ? (value ?? tally.total) : undefined}
      loading={tally.state === "loading"}
      {...(segments && { segments })}
      {...(onOpen && { onOpen })}
    >
      {tally.state === "counted" && tally.total > 0 && children}
    </StatTile>
  );
}

/** The editors the space opened last, newest first, each opening again. */
function Recent({
  space,
  resources,
  extensions,
}: {
  space: string;
  resources: Loaded<readonly Resource[]>;
  extensions: ListServices["extensions"];
}) {
  const { recent, editors } = useWorkbench();
  useChanges(recent.changes);
  useChanges(extensions.changes);
  const entries = recent.list(space).slice(0, 5);
  if (entries.length === 0) return null;
  const known = resources.state === "ready" ? resources.value : [];
  return (
    <section aria-label="Recent" className="mb-2.5 grid gap-2">
      <h2 className="text-2xs font-semibold text-support">Recent</h2>
      <ul className="grid">
        {entries.map((entry) => {
          const row = recentRow(entry, known, extensions);
          const Icon = editors.resolve(entry.uri)?.icon;
          const detail = [row.kind, row.description]
            .filter(Boolean)
            .join(" · ");
          return (
            <li key={entry.uri}>
              <button
                type="button"
                onClick={() => {
                  editors.open(entry.uri);
                }}
                className="flex h-7 w-full min-w-0 items-center gap-2 rounded-md text-left outline-none hover:bg-row-hover focus-visible:shadow-[var(--focus-ring)]"
              >
                {Icon && (
                  <Icon
                    uri={entry.uri}
                    className="size-3.5 shrink-0 text-support"
                  />
                )}
                <span className="truncate">{row.label}</span>
                {detail && (
                  <span className="truncate text-xs text-support">
                    {detail}
                  </span>
                )}
              </button>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

/** The keys that open things, from the keybinding registry. */
function Keys() {
  const { keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const keys = (command: string) => {
    const binding = keybindings.primary(command);
    return binding && keybindings.label(binding.presses);
  };
  const quickOpen = keys("workbench.action.quickOpen");
  const commands = keys("workbench.action.showCommands");
  const hints: KeyHint[] = [
    ...(quickOpen
      ? [{ id: "quickOpen", keys: quickOpen, label: "Go to resource" }]
      : []),
    ...(commands
      ? [{ id: "commands", keys: commands, label: "Commands" }]
      : []),
    ...(quickOpen
      ? [
          {
            id: "lists",
            keys: `${quickOpen} :`,
            label: (
              <>
                Open a list, k9s style:{" "}
                <span className="font-mono">:deploy payments</span>
              </>
            ),
          },
        ]
      : []),
  ];
  return <KeyHints hints={hints} />;
}
