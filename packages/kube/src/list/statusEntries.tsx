import {
  leastReady,
  readiness,
  refusal,
  showsRows,
  type Parts,
  type PartState,
  type PodsJoin,
  type ViewState,
} from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import {
  errorOneLine,
  errorText,
  useChanges,
  useWorkbench,
  type ErrorLike,
  type StatusEntry,
} from "@twigo/workbench";
import { servedAs, useClusterVersion, type Discovery } from "../discovery";
import {
  byHealth,
  HEALTH,
  healthValues,
  statusColumn,
  type Health,
} from "../columns";
import { inText, singularTitle } from "../kinds";
import type { ListServices } from "../services";
import { parseListUri } from "../uri";
import { caused, statusWord, type Failure } from "./errorWords";
import { stateLabel, type ListStatus, type ListStatuses } from "./listStatus";
import { namespaceWords } from "./scope";

const CONNECTION: Readonly<
  Record<Exclude<ViewState["state"], "error">, { tone: Tone; text: string }>
> = {
  ready: { tone: "ok", text: "Connected" },
  relisting: { tone: "ok", text: "Connected" },
  stale: { tone: "warn", text: "Reconnecting" },
  queued: { tone: "warn", text: "Waiting" },
  connecting: { tone: "warn", text: "Connecting" },
  syncing: { tone: "warn", text: "Syncing" },
  forbidden: { tone: "error", text: "Forbidden" },
  unauthorized: { tone: "error", text: "Unauthorized" },
};

/** The status bar's word and tone for a state; an error says the word of its code's family. */
function connectionOf(state: ViewState): { tone: Tone; text: string } {
  return state.state === "error"
    ? { tone: "error", text: statusWord(state.error) }
    : CONNECTION[state.state];
}

/** What kept a state from being well: the cluster's refusal, or the failure a waiting list met last. */
function failureOf(state: ViewState): ErrorLike | undefined {
  return state.state === "connecting" || state.state === "stale"
    ? state.cause
    : refusal(state);
}

const LOADING: ReadonlySet<ViewState["state"]> = new Set([
  "connecting",
  "syncing",
]);

const TOOLTIP_NAMES = 6;

export interface PartsLine {
  readonly text: string;
  readonly tone: Tone;
  readonly tooltip: string;
}

interface Kind {
  readonly state: ViewState;
  readonly shown: boolean;
  readonly parts: PartState[];
}

/**
 * The words of the least ready part and how many of the parts are in that
 * state, connecting and syncing ones counting as one, loading, with each kind
 * of trouble in the tooltip, the worst first; none for a list of one part,
 * which its own state says.
 */
export function partsLine({
  count,
  unready: sent,
}: Parts): PartsLine | undefined {
  if (count < 2 || sent.length === 0) return undefined;
  const unready = sent.map(asSeen);
  const worst = leastReady(unready.map(({ state }) => state));
  const kinds = new Map<string, Kind>();
  for (const part of unready) {
    const key = JSON.stringify([
      part.state.state === "syncing" ? "syncing" : part.state,
      part.shown,
    ]);
    const kind = kinds.get(key) ?? {
      state: part.state,
      shown: part.shown,
      parts: [],
    };
    kind.parts.push(part);
    kinds.set(key, kind);
  }
  const loading = LOADING.has(worst.state);
  const alike = unready.filter(({ state }) =>
    loading ? LOADING.has(state.state) : state.state === worst.state,
  );
  const syncing = alike.flatMap(({ state }) =>
    state.state === "syncing" ? [state] : [],
  );
  const said = syncing.length > 0 ? leastReady(syncing) : worst;
  const { text, tone } = connectionOf(worst);
  return {
    text: `${stateLabel(said) ?? text} · ${alike.length} of ${count} namespaces`,
    tone,
    tooltip: [...kinds.values()]
      .sort((a, b) => readiness(b.state) - readiness(a.state))
      .map(describe)
      .join("\n"),
  };
}

/** A part whose first list broke off holds no rows: it is connecting again, as Rust says of a list that shows none. */
function asSeen(part: PartState): PartState {
  return part.state.state === "stale" && !part.shown
    ? {
        ...part,
        state: {
          state: "connecting",
          ...(part.state.cause && { cause: part.state.cause }),
        },
      }
    : part;
}

function describe({ state, shown, parts }: Kind): string {
  const where = namesOf(parts, state.state === "syncing");
  switch (state.state) {
    case "forbidden":
    case "unauthorized":
    case "error":
      return `${where}: ${errorOneLine(refusal(state))}`;
    case "queued":
      return `${where}: ${shown ? "rows as last listed" : "no rows yet"}`;
    case "connecting":
      return `${where}: connecting${caused(state.cause)}`;
    case "syncing":
      return `${where}: loading`;
    case "stale":
      return `${where}: no updates, reconnecting${caused(state.cause)}`;
    case "relisting":
      return `${where}: relisting`;
    case "ready":
      return where;
  }
}

/** Parts by name, the first few; a part of a kind this webview does not know is counted and not named. */
function namesOf(parts: readonly PartState[], loaded: boolean): string {
  const named = parts.flatMap(({ part, state }) =>
    part.kind !== "namespace"
      ? []
      : [
          loaded && state.state === "syncing"
            ? `${part.name} (${state.loaded.toLocaleString("en")})`
            : part.name,
        ],
  );
  const head = named.slice(0, TOOLTIP_NAMES).join(", ");
  const rest = parts.length - Math.min(named.length, TOOLTIP_NAMES);
  if (rest === 0) return head;
  if (head !== "") return `${head} and ${rest} more`;
  return `${rest} ${rest === 1 ? "part" : "parts"}`;
}

/**
 * What the cluster entry says of a list: its status, but for a list of one
 * part whose rows are shown, that part's own state, as the status calls a part
 * that waits for a stream slot after its list `stale`.
 */
function spoken({ status, parts }: ListStatus): ViewState {
  const [only] = parts.unready;
  return parts.count === 1 && only?.shown ? only.state : status;
}

/**
 * What the entry says of a space when no list does: `Connected` while the rail's
 * tile is ok, else the tile's own words, `Connecting`, or the word a failed
 * list would say for the error that stopped discovery.
 */
function ofSpace(
  { tone, label }: { tone: Tone; label: string },
  unreachable: Failure | undefined,
): { tone: Tone; text: string } {
  if (tone === "ok") return CONNECTION.ready;
  return { tone, text: unreachable ? statusWord(unreachable) : label };
}

/**
 * The active space's cluster after the space's own entry: its connection
 * as the active list sees it, else as the rail's tile does, and its
 * Kubernetes version when the space has one context. While connected it reads
 * `Connected · v1.37.0`, whatever editor is active, and while it is not,
 * `Connecting` or why it cannot; a list in a worse state says it while it is
 * the active one.
 */
export function clusterEntries(
  statuses: ListStatuses,
  discovery: Discovery,
): () => readonly StatusEntry[] {
  return function useClusterEntries() {
    const { spaces, editors, spaceStatus } = useWorkbench();
    useChanges(spaces.changes);
    useChanges(editors.changes);
    useChanges(statuses.changes);
    useChanges(spaceStatus.changes);
    const [only, ...more] = spaces.active?.contexts ?? [];
    const known = useClusterVersion(
      discovery,
      more.length === 0 ? only : undefined,
    )?.gitVersion;

    const active = editors.active;
    const list = active === undefined ? undefined : statuses.get(active);
    const line = list && partsLine(list.parts);
    if (line) {
      return [
        {
          id: "cluster",
          text: line.text,
          tone: line.tone,
          tooltip: [line.tooltip, known && `Kubernetes ${known}`]
            .filter(Boolean)
            .join("\n"),
        },
      ];
    }
    const state = list && spoken(list);
    const reach = spaces.active && spaceStatus.get(spaces.active.id);
    const found = spaces.active && discovery.last(spaces.active.id);
    const unreachable = found?.state === "failed" ? found.error : undefined;
    const connection = state
      ? connectionOf(state)
      : reach && ofSpace(reach, unreachable);
    if (!connection && !known) return [];
    const healthy = !connection || connection.tone === "ok";
    const failure = state ? failureOf(state) : unreachable;
    const tooltip = [
      [connection?.text, known && `Kubernetes ${known}`]
        .filter(Boolean)
        .join(" · "),
      failure && errorText(failure),
    ]
      .filter(Boolean)
      .join("\n");
    const left =
      list && healthy && list.parts.omitted > 0
        ? { title: list.title, ...list.parts }
        : undefined;
    return [
      {
        id: "cluster",
        text: left
          ? `${String(left.count)} of ${String(left.count + left.omitted)} namespaces`
          : healthy && known
            ? [connection?.text, known].filter(Boolean).join(" · ")
            : ((state && stateLabel(state)) ?? connection?.text ?? ""),
        ...(left && { quiet: true }),
        ...(connection && { tone: connection.tone }),
        tooltip: left
          ? [
              `${left.title} in the ${namespaceWords(left.count)} these credentials may list; ${String(left.omitted)} ${left.omitted === 1 ? "other is" : "others are"} left out`,
              tooltip,
            ]
              .filter(Boolean)
              .join("\n")
          : tooltip,
      },
    ];
  };
}

const ORDER: readonly Health[] = ["error", "warn"];

/** Why a list of a kind that owns pods says its health from its own columns alone, where it does. */
export function unreadPods(joined: PodsJoin | null): string | undefined {
  switch (joined?.state) {
    case "pastShare":
      return "Pods were not read: the list names more namespaces than its share of the cluster's watches.";
    case "refused":
      return `Pods were not read: ${errorOneLine(joined.error)}`;
    case "refusedIn":
      return `Pods of ${joined.namespaces.join(", ")} were not read: ${errorOneLine(joined.error)}`;
    case "read":
    case undefined:
      return undefined;
  }
}

/**
 * The active list's rows, and how many fail or wait (ARCHITECTURE 4.1); a
 * click on a count shows only those rows.
 */
export function listEntries({
  statuses,
  states,
  discovery,
}: Pick<
  ListServices,
  "statuses" | "states" | "discovery"
>): () => readonly StatusEntry[] {
  return function useListEntries() {
    const { editors } = useWorkbench();
    useChanges(editors.changes);
    useChanges(statuses.changes);
    useChanges(discovery.changes);
    const active = editors.active;
    const list = active === undefined ? undefined : statuses.get(active);
    const input = active === undefined ? undefined : parseListUri(active);
    if (!active || !list || !input || !showsRows(list.status)) return [];
    const column = statusColumn(input.gvr);
    const counts = column && byHealth(input.gvr, column, list.counts);
    const found = discovery.last(input.space);
    const kind =
      found?.state === "ready"
        ? servedAs(found.value, input.gvr)?.kind
        : undefined;
    const rows =
      list.total === 1 && kind !== undefined
        ? singularTitle(kind)
        : inText(list.title);
    return [
      { id: "rows", text: `${list.total.toLocaleString("en")} ${rows}` },
      ...(counts
        ? ORDER.filter((health) => counts[health].count > 0).map(
            (health): StatusEntry => ({
              id: health,
              text: `${counts[health].count.toLocaleString("en")} ${HEALTH[health].name}`,
              tone: health === "error" ? "error" : "warn",
              tooltip: [
                counts[health].values.map((value) => value.value).join(", "),
                unreadPods(list.joined),
              ]
                .filter(Boolean)
                .join("\n"),
              run: () => {
                states.setHealth(active, {
                  health,
                  values: healthValues(counts[health]),
                });
              },
            }),
          )
        : []),
    ];
  };
}
