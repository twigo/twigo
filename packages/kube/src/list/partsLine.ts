import {
  leastReady,
  readiness,
  refusal,
  type Parts,
  type PartState,
  type ViewState,
} from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import { errorOneLine } from "@twigo/workbench";
import { caused } from "./errorWords";
import { stateLabel, stateTone } from "./listStatus";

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
  return {
    text: `${stateLabel(said)} · ${alike.length} of ${count} namespaces`,
    tone: stateTone(said),
    tooltip: [...kinds.values()]
      .sort((a, b) => readiness(b.state) - readiness(a.state))
      .map(describe)
      .join("\n"),
  };
}

/** A part whose first list broke off holds no rows: it is connecting again, as Rust says of a list that shows none. */
export function asSeen(part: PartState): PartState {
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
