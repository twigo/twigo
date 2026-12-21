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

/**
 * The rows that must not leave a group that folds its empty places when they
 * empty: the ones with something in them, not in the scope before, and the
 * one that is open.
 */
export function stayingPlaces(
  groups: readonly PlaceGroup[],
  active: string | undefined,
): string[] {
  return groups
    .filter(foldsEmpty)
    .flatMap((group) =>
      group.places
        .filter(
          ({ uri, numbers }) =>
            uri === active || (!numbers?.stale && (numbers?.total ?? 0) > 0),
        )
        .map((place) => placeRowId(group, place)),
    );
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
    readonly staying: ReadonlySet<string>;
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
    const { id, caption, open = true, failing } = group;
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
      open
        ? { ...row, open }
        : { ...row, open, ...(failing !== undefined && { failing }) },
    );
    if (open) addContent(group, group.places, id);
  };
  for (const group of groups) {
    const { id, caption, open = true, failing } = group;
    if (caption === undefined) {
      addContent(group, group.places, undefined);
    } else if (!open) {
      rows.push({
        kind: "caption",
        id,
        label: caption,
        open,
        ...(failing !== undefined && { failing }),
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
        : empty.filter((place) => !staying.has(placeRowId(group, place)));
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
