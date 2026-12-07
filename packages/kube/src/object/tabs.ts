import type { Gvr } from "@twigo/protocol";
import { Changes } from "@twigo/workbench";

export type ObjectTab = "overview" | "yaml" | "events" | "related" | "history";

const TITLES: Readonly<Record<ObjectTab, string>> = {
  overview: "Overview",
  yaml: "YAML",
  events: "Events",
  related: "Related",
  history: "History",
};

const COMMON: readonly ObjectTab[] = ["overview", "yaml", "events", "related"];

/** The workloads whose revisions the History view lists (ARCHITECTURE 4.3). */
const ROLLING = new Set(["deployments", "statefulsets", "daemonsets"]);

export function hasHistory(gvr: Gvr): boolean {
  return gvr.group === "apps" && ROLLING.has(gvr.resource);
}

export function objectTabs(
  gvr: Gvr,
): readonly { id: ObjectTab; title: string }[] {
  return [...COMMON, ...(hasHistory(gvr) ? (["history"] as const) : [])].map(
    (id) => ({ id, title: TITLES[id] }),
  );
}

/** The view an object shows: the one asked for, or the Overview where its kind has no such view. */
export function viewOf(tab: ObjectTab, gvr: Gvr): ObjectTab {
  return tab === "history" && !hasHistory(gvr) ? "overview" : tab;
}

export function tabTitle(tab: ObjectTab): string {
  return TITLES[tab];
}

/** The view each open object editor shows, by its URI. */
export class ObjectTabs {
  readonly changes = new Changes();
  readonly #tabs = new Map<string, ObjectTab>();

  get(uri: string): ObjectTab {
    return this.#tabs.get(uri) ?? "overview";
  }

  set(uri: string, tab: ObjectTab): void {
    if (this.get(uri) === tab) return;
    this.#tabs.set(uri, tab);
    this.changes.emit();
  }
}
