import {
  refusal,
  showsRows,
  type Gvr,
  type Parts,
  type PodsJoin,
  type ViewState,
} from "@twigo/protocol";
import type { Tone } from "@twigo/ui";
import {
  errorOneLine,
  isClusterFailure,
  type ErrorLike,
} from "@twigo/workbench";
import { hasHealth } from "../columns";
import { lostBy, lostIn } from "../connection";
import { inText, singularTitle } from "../kinds";
import { stateLabel, stateTone, type ListStatus } from "./listStatus";
import { asSeen, partsLine } from "./partsLine";
import { namespaceWords } from "./scope";

/** One thing a list says of itself before its filter: a state in its tone, or a quiet fact. */
export interface ListNote {
  readonly text: string;
  readonly tone?: Tone;
  /** What hover says beyond the text. */
  readonly tooltip?: string;
}

/** What gives up its words with the room: nothing, all but trouble, and trouble too. */
export const NOTES_FOLDS = [0, 1, 2] as const;
export type NotesFold = (typeof NOTES_FOLDS)[number];

/** Whether a note says that the list is not whole or not up to date, and not only that it takes its time. */
export const isTrouble = ({ tone }: ListNote): boolean =>
  tone === "warn" || tone === "error";

/** Whether a line over the view says it, where one is on screen. */
const lineSays = (lined: boolean, cause: ErrorLike | undefined): boolean =>
  lined && cause !== undefined && isClusterFailure(cause.code);

/**
 * What a list says of itself before its filter (ARCHITECTURE 4.4), the worst
 * first: what keeps it from being whole or up to date, what it cannot tell,
 * and what it leaves out. What its body says in the rows' place it leaves to the body, a
 * connection that is lost to the cluster's card, and why its cluster is not
 * read to the line over it, where `lined` says there is one.
 */
export function listNotes(
  list: ListStatus,
  gvr: Gvr,
  lined = false,
): readonly ListNote[] {
  const shows = showsRows(list.status);
  const state = stateNote(list, gvr, lined);
  const { joined } = list;
  const said =
    joined !== null && "error" in joined && lineSays(lined, joined.error);
  const unread = shows && !said ? unreadPods(joined) : undefined;
  return [
    ...(state ? [state] : shows ? leftOut(list) : []),
    ...(shows ? unknownHealth(list) : []),
    ...(unread === undefined
      ? []
      : [{ text: "Pods not read", tooltip: unread }]),
  ].sort((a, b) => Number(isTrouble(b)) - Number(isTrouble(a)));
}

function stateNote(
  list: ListStatus,
  gvr: Gvr,
  lined: boolean,
): ListNote | undefined {
  const line = partsLine(toldParts(list, gvr, lined));
  if (line) return line;
  const state = spoken(list);
  const says =
    state.state === "queued" ||
    (state.state === "syncing" && state.loaded > 0) ||
    (state.state === "stale" &&
      !lostIn(list, gvr) &&
      !lineSays(lined, state.cause));
  if (!says) return undefined;
  const cause = state.state === "stale" ? state.cause : undefined;
  return {
    text: stateLabel(state),
    tone: stateTone(state),
    ...(cause && { tooltip: errorOneLine(cause) }),
  };
}

/**
 * The parts whose state the strip says. One that lists again or only lost its
 * connection keeps its rows, and the card says the connection; one that
 * connects along with the whole list shows as the skeleton.
 */
function toldParts(
  { status, parts }: ListStatus,
  gvr: Gvr,
  lined: boolean,
): Parts {
  const connects = status.state === "connecting";
  return {
    ...parts,
    unready: parts.unready.filter(
      (part) =>
        !lineSays(lined, causeOf(part.state)) &&
        (part.shown
          ? part.state.state !== "relisting" && !lostBy(part.state, gvr)
          : !connects || asSeen(part).state.state !== "connecting"),
    ),
  };
}

function causeOf(state: ViewState): ErrorLike | undefined {
  if (state.state === "stale" || state.state === "connecting")
    return state.cause;
  if (state.state === "unauthorized") return refusal(state);
  return state.state === "error" ? state.error : undefined;
}

/**
 * The state of a list, but for a list of one part whose rows are shown, that
 * part's own state, as the list's calls a part that waits for a stream slot
 * `stale`.
 */
function spoken({ status, parts }: ListStatus): ViewState {
  const [only] = parts.unready;
  return parts.count === 1 && only?.shown ? only.state : status;
}

function leftOut({ title, parts: { count, omitted } }: ListStatus): ListNote[] {
  if (omitted === 0) return [];
  return [
    {
      text: `${String(count)} of ${namespaceWords(count + omitted)}`,
      tooltip: `${title} in the ${namespaceWords(count)} these credentials may list; ${String(omitted)} ${omitted === 1 ? "other is" : "others are"} left out`,
    },
  ];
}

function unknownHealth({ healthUnread }: ListStatus): ListNote[] {
  if (!healthUnread || healthUnread.rows === 0) return [];
  const { rows, extension, message } = healthUnread;
  return [
    {
      text: `Health unknown for ${rows.toLocaleString("en")} ${rows === 1 ? "row" : "rows"}`,
      tone: "warn",
      tooltip: `${extension}: ${message}`,
    },
  ];
}

/** Why a list of a kind that owns pods says its health from its own columns alone, where it does. */
export function unreadPods(joined: PodsJoin | null): string | undefined {
  switch (joined?.state) {
    case "pastShare":
      return "Pods were not read: the list reads more namespaces than its share of the cluster's watches.";
    case "refused":
      return `Pods were not read: ${errorOneLine(joined.error)}`;
    case "refusedIn":
      return `Pods of ${joined.namespaces.join(", ")} were not read: ${errorOneLine(joined.error)}`;
    case "read":
    case undefined:
      return undefined;
  }
}

/** How many rows a list has and what it calls them: `79`, `config maps`. */
export interface RowCount {
  readonly total: string;
  readonly things: string;
}

/** The rows of a list whose health does not count them; `kind` is what discovery calls one. */
export function rowsOf(
  { status, title, total, columns }: ListStatus,
  kind: string | undefined,
): RowCount | undefined {
  if (!showsRows(status) || hasHealth(columns)) return undefined;
  return {
    total: total.toLocaleString("en"),
    things:
      total === 1 && kind !== undefined ? singularTitle(kind) : inText(title),
  };
}
