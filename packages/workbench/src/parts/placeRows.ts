import type { PlaceRow } from "@twigo/ui";
import type { Place, PlaceGroup } from "../views/registry";

/** A place's row id: two groups may hold one address, a kind and a pinned list of it. */
export const placeRowId = (group: PlaceGroup, place: Place): string =>
  `${group.id} ${place.uri}`;

/** The key the choice to show a group's empty places is kept under, beside whether it is open. */
export const emptyKey = (group: string): string => `${group}/empty`;

/** Only a caption has the button that brings back what it leaves out. */
const foldsEmpty = (group: PlaceGroup): boolean =>
  group.foldsEmpty === true && group.caption !== undefined;

/** The rows that stay in a group that folds its empty places though they count nothing. */
export interface Staying {
  /** Had something in the scope, or were open. */
  readonly kept: ReadonlySet<string>;
  /** Showed before their number came, with the pointer over the list, until it leaves. */
  readonly held: ReadonlySet<string>;
}

export const NONE_STAYING: Staying = { kept: new Set(), held: new Set() };

/**
 * `before` with the rows that must not leave by themselves from now on, the
 * same object where there are none to add: a click would land on the row that
 * comes in their place. `pointed` says that the pointer is over the list.
 */
export function stayingPlaces(
  groups: readonly PlaceGroup[],
  {
    active,
    pointed,
    before,
  }: {
    readonly active: string | undefined;
    readonly pointed: boolean;
    readonly before: Staying;
  },
): Staying {
  const kept = new Set(before.kept);
  const held = new Set(before.held);
  for (const group of groups.filter(foldsEmpty))
    for (const place of group.places) {
      const { total, stale } = place.numbers ?? {};
      if (place.uri === active || (total !== undefined && total > 0 && !stale))
        kept.add(placeRowId(group, place));
      else if (pointed && group.open !== false && total !== 0)
        held.add(placeRowId(group, place));
    }
  return kept.size > before.kept.size || held.size > before.held.size
    ? { kept, held }
    : before;
}

/**
 * The sources' groups as one flat list of rows: a caption or a group and,
 * while it is open, what it holds. A group that folds its empty places leaves
 * out those that count nothing, but for the active one and those `staying`,
 * and says how many wait, unless `showsEmpty` it.
 */
export function placeRows(
  groups: readonly PlaceGroup[],
  {
    active,
    staying,
    showsEmpty,
  }: {
    readonly active: string | undefined;
    readonly staying: Staying;
    readonly showsEmpty: (group: string) => boolean;
  },
): PlaceRow[] {
  const rows: PlaceRow[] = [];
  const addContent = (
    group: PlaceGroup,
    places: readonly Place[],
    parent: string | undefined,
  ) => {
    for (const nested of group.groups ?? []) addNested(nested, parent);
    for (const place of places) {
      const { uri, ...shown } = place;
      rows.push({
        ...shown,
        kind: "place",
        id: placeRowId(group, place),
        address: uri,
        ...(parent !== undefined && { parent }),
      });
    }
  };
  const addNested = (group: PlaceGroup, parent: string | undefined) => {
    const { id, caption, open = true, numbers } = group;
    if (caption === undefined) {
      addContent(group, group.places, parent);
      return;
    }
    const row = {
      kind: "group",
      id,
      label: caption,
      letter: caption.charAt(0).toUpperCase(),
      ...(parent !== undefined && { parent }),
    } as const;
    rows.push(
      open ? { ...row, open } : { ...row, open, ...(numbers && { numbers }) },
    );
    if (open) addContent(group, group.places, id);
  };
  for (const group of groups) {
    const { id, caption, open = true, numbers } = group;
    if (caption === undefined) {
      addContent(group, group.places, undefined);
    } else if (!open) {
      rows.push({
        kind: "caption",
        id,
        label: caption,
        open,
        ...(numbers && { numbers }),
      });
    } else {
      const empty = foldsEmpty(group)
        ? group.places.filter(
            (place) => place.numbers?.total === 0 && place.uri !== active,
          )
        : [];
      const shown = showsEmpty(id);
      const hidden = shown
        ? []
        : empty.filter((place) => {
            const row = placeRowId(group, place);
            return !staying.kept.has(row) && !staying.held.has(row);
          });
      const count = (shown ? empty : hidden).length;
      rows.push({
        kind: "caption",
        id,
        label: caption,
        open,
        ...(count > 0 && { empty: { count, shown } }),
      });
      addContent(
        group,
        group.places.filter((place) => !hidden.includes(place)),
        id,
      );
    }
  }
  return rows;
}
