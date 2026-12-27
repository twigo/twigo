import type {
  Extension,
  ExtensionAbout,
  ExtensionKind,
  Extensions,
  Resource,
} from "@twigo/protocol";
import { isBuiltIn, kindKey } from "../kinds";

/** An extension with words of its own to show: the installed one's, else the store's. */
export interface Listed {
  readonly name: string;
  readonly icon: string | null;
  readonly about: ExtensionAbout;
  /** Whose the installed one is, none where the store only offers it. */
  readonly installed: "own" | "store" | null;
  /** The version the store offers in place of the one it installed. */
  readonly newer: string | null;
}

/** An installed extension whose file is not used, and why. */
export interface Refused {
  readonly name: string;
  readonly icon: string | null;
  readonly installed: "own" | "store";
  readonly at: string | null;
  readonly message: string;
  /** As a listed one's: what this Twigo reads of the store is not what it refuses here. */
  readonly newer: string | null;
}

export type Entry = Listed | Refused;

export const isListed = (entry: Entry): entry is Listed => "about" in entry;

const whose = ({ own }: Extension) => (own ? "own" : "store");

/** The extension called `name`, none where neither the person nor the store has it. */
export function entryOf(
  { installed, offered }: Extensions,
  name: string,
): Entry | undefined {
  const mine = installed.find((one) => one.name === name);
  const store = offered?.find((one) => one.name === name);
  if (!mine)
    return (
      store && {
        name,
        icon: store.icon,
        about: store.about,
        installed: null,
        newer: null,
      }
    );
  const { icon, file } = mine;
  const from = whose(mine);
  const version = mine.own ? null : (store?.about.version ?? null);
  if (file.state === "refused") {
    const { at, message } = file;
    return { name, icon, installed: from, at, message, newer: version };
  }
  const newer = version === file.version ? null : version;
  return { name, icon, about: file, installed: from, newer };
}

/** The parts of the page's list, each in the order of its titles. */
export interface Shelf {
  /** What the active cluster has something to show of. */
  readonly fitting: readonly Listed[];
  readonly installed: readonly Entry[];
  readonly others: readonly Listed[];
}

/**
 * Sorts what is installed and offered into the page's parts. One in `stays`,
 * installed from the page since it opened, keeps the place it had while only
 * the store offered it.
 */
export function shelve(
  set: Extensions,
  served: readonly Resource[] | undefined,
  stays: ReadonlySet<string>,
): Shelf {
  const offered = new Set(set.offered?.map(({ name }) => name));
  const names = new Set([...set.installed.map(({ name }) => name), ...offered]);
  const keys = new Set(served?.map(({ gvr }) => kindKey(gvr)));
  const entries = [...names]
    .flatMap((name) => entryOf(set, name) ?? [])
    .sort((one, other) => titled(one).localeCompare(titled(other)));
  const fitting: Listed[] = [];
  const installed: Entry[] = [];
  const others: Listed[] = [];
  for (const entry of entries) {
    if (
      !isListed(entry) ||
      (entry.installed && !(stays.has(entry.name) && offered.has(entry.name)))
    )
      installed.push(entry);
    else (fits(entry.about, keys) ? fitting : others).push(entry);
  }
  return { fitting, installed, others };
}

const titled = (entry: Entry) =>
  isListed(entry) ? entry.about.title : entry.name;

/**
 * Whether a cluster that serves `keys` has what the extension speaks of: a
 * custom kind of its own, since every cluster has the built-in ones, or any
 * kind where it speaks of those alone.
 */
function fits({ kinds }: ExtensionAbout, keys: ReadonlySet<string>): boolean {
  const custom = kinds.filter((kind) => !isBuiltIn(kind));
  return (custom.length > 0 ? custom : kinds).some((kind) =>
    keys.has(kindKey(kind)),
  );
}

/** The kind an extension is opened and previewed by: the first it gives a place, else its first. */
export const mainKind = ({
  kinds,
}: ExtensionAbout): ExtensionKind | undefined =>
  kinds.find(({ place }) => place) ?? kinds[0];

/** Whether the words typed into the search are in what the entry says of itself. */
export function matches(entry: Entry, typed: string): boolean {
  const words = typed.trim().toLowerCase();
  const said = isListed(entry)
    ? [
        entry.name,
        entry.about.title,
        entry.about.summary,
        ...entry.about.kinds.map(({ kind }) => kind),
      ]
    : [entry.name];
  return said.some((text) => text.toLowerCase().includes(words));
}
