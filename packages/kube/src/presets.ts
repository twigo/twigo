import * as v from "valibot";
import type { Gvr } from "@twigo/protocol";
import {
  appKeys,
  Changes,
  type AppKey,
  type StateStore,
} from "@twigo/workbench";
import { WORKLOAD_COLUMN } from "./columns";
import { PODS } from "./kinds";

/** Columns the user showed or hid, by name; the rest follow their priority. */
export type ColumnChoices = Readonly<Record<string, boolean>>;

/** How a kind's tables look, as the user left them (ARCHITECTURE 4.4). */
export interface ListPreset {
  readonly columns: ColumnChoices;
  /** Widths the user dragged or fitted, by column name. */
  readonly widths: Readonly<Record<string, number>>;
  /** The column the rows are grouped by; empty for none, absent until the person chose. */
  readonly group?: string;
}

const EMPTY: ListPreset = { columns: {}, widths: {} };

const PRESETS = appKeys<ListPreset>("list/", {
  version: 1,
  schema: v.object({
    columns: v.fallback(v.record(v.string(), v.boolean()), {}),
    widths: v.fallback(
      v.record(v.string(), v.pipe(v.number(), v.gtValue(0))),
      {},
    ),
    group: v.fallback(v.optional(v.string()), undefined),
  }),
  fallback: EMPTY,
});

export function presetKey(gvr: Gvr): AppKey<ListPreset> {
  return PRESETS.of(`${gvr.group}/${gvr.resource}`);
}

/** The column a kind's rows are grouped by: the person's choice, else the kind's own, which pods have. */
export function groupedBy(
  { group, resource }: Gvr,
  preset: ListPreset,
): string | undefined {
  const own =
    group === PODS.group && resource === PODS.resource ? WORKLOAD_COLUMN : "";
  return (preset.group ?? own) || undefined;
}

/**
 * Each kind's columns, widths and grouping, for every space, in the app's
 * state: kept by column name, so a column a space adds, such as Context,
 * shows unless the user hid it.
 */
export class ListPresets {
  readonly changes = new Changes();
  readonly #presets = new Map<string, ListPreset>();

  constructor(private readonly state: StateStore) {}

  get(gvr: Gvr): ListPreset {
    const key = presetKey(gvr);
    let preset = this.#presets.get(key.name);
    if (!preset) {
      preset = this.state.get(null, key);
      this.#presets.set(key.name, preset);
    }
    return preset;
  }

  showColumn(gvr: Gvr, column: string, shown: boolean): void {
    const preset = this.get(gvr);
    this.#set(gvr, {
      ...preset,
      columns: { ...preset.columns, [column]: shown },
    });
  }

  resize(gvr: Gvr, column: string, width: number): void {
    const preset = this.get(gvr);
    this.#set(gvr, {
      ...preset,
      widths: { ...preset.widths, [column]: Math.round(width) },
    });
  }

  /** Undefined lists the rows ungrouped. */
  groupBy(gvr: Gvr, column: string | undefined): void {
    this.#set(gvr, { ...this.get(gvr), group: column ?? "" });
  }

  #set(gvr: Gvr, preset: ListPreset): void {
    const key = presetKey(gvr);
    this.#presets.set(key.name, preset);
    this.state.set(null, key, preset);
    this.changes.emit();
  }
}
