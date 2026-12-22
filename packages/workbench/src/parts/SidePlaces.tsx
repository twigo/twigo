import { Fragment, useState } from "react";
import * as v from "valibot";
import { PlaceList, Skeleton } from "@twigo/ui";
import { useListRegistration } from "../lists/react";
import { useChanges, useWorkbench } from "../react";
import { spaceKey } from "../state/keys";
import type { Folds, Places, PlaceSource } from "../views/registry";
import {
  emptyKey,
  NONE_STAYING,
  placeRowId,
  placeRows,
  stayingPlaces,
} from "./placeRows";

/** What the person folded or unfolded: a group's id to whether it is open, and `<id>/empty` to whether its empty places show. */
const FOLDS = spaceKey("places", {
  version: 1,
  schema: v.record(v.string(), v.boolean()),
  fallback: {},
});

interface Found {
  readonly source: string;
  readonly places: Places;
}

interface Reading {
  readonly space: string;
  readonly folds: Folds;
}

/** The places of every source, in their order, as one list for the space. */
export function SidePlaces({ space }: { space: string }) {
  const { views, spaces } = useWorkbench();
  useChanges(views.changes);
  useChanges(spaces.changes);
  const folded = spaces.kept(space, FOLDS);
  return (
    <Sources
      sources={views.places()}
      space={space}
      folds={{ isOpen: (group, byDefault) => folded[group] ?? byDefault }}
      found={[]}
    />
  );
}

/**
 * A source's hook runs in a component of its own, one inside the other, so
 * that sources can come and go; the last of them draws the list.
 */
function Sources({
  sources: [source, ...rest],
  found,
  ...reading
}: Reading & {
  sources: readonly PlaceSource[];
  found: readonly Found[];
}) {
  if (!source) return <PlaceTree {...reading} found={found} />;
  return (
    <Source
      key={source.id}
      {...reading}
      source={source}
      rest={rest}
      found={found}
    />
  );
}

function Source({
  source,
  rest,
  found,
  space,
  folds,
}: Reading & {
  source: PlaceSource;
  rest: readonly PlaceSource[];
  found: readonly Found[];
}) {
  const places = source.usePlaces(space, folds);
  return (
    <Sources
      sources={rest}
      space={space}
      folds={folds}
      found={[...found, { source: source.id, places }]}
    />
  );
}

function PlaceTree({
  space,
  folds,
  found,
}: Reading & { found: readonly Found[] }) {
  const { spaces, editors } = useWorkbench();
  useChanges(editors.changes);
  const register = useListRegistration();
  const groups = found.flatMap(({ places }) => places.groups);
  const active = editors.active;
  const loading = found.some(({ places }) => places.loading);
  // A row never leaves under the pointer, since a click would then land on
  // another. A place that had something, or was open, stays at nothing until
  // the scope changes, its source loads anew, the space is shown again, or
  // the person hides the empty ones; one that showed before its number came,
  // until the pointer leaves the list.
  const scope = loading ? undefined : spaces.state(space).namespaces.join();
  const [pointed, setPointed] = useState(false);
  const [stays, setStays] = useState({ scope, staying: NONE_STAYING });
  const before = stays.scope === scope ? stays.staying : NONE_STAYING;
  const staying = stayingPlaces(groups, { active, pointed, before });
  if (stays.scope !== scope || staying !== before) {
    setStays({ scope, staying });
  }
  const rows = placeRows(groups, {
    active,
    staying,
    showsEmpty: (group) => folds.isOpen(emptyKey(group), false),
  });

  const keep = (key: string, value: boolean) => {
    spaces.keep(space, FOLDS, {
      ...spaces.kept(space, FOLDS),
      [key]: value,
    });
  };

  return (
    <div
      className="h-full"
      // React tells an enter by what the pointer leaves, and Chromium has it
      // leave nothing where another space's list was under it.
      onPointerOver={() => {
        setPointed(true);
      }}
      onPointerLeave={() => {
        setPointed(false);
        if (staying.held.size > 0)
          setStays({ scope, staying: { ...staying, held: new Set() } });
      }}
    >
      <PlaceList
        label="Places"
        rows={rows}
        {...(active !== undefined && { active })}
        onOpen={(address, keepOpen) => {
          editors.open(address, { preview: !keepOpen, preserveFocus: true });
        }}
        onToggle={(id) => {
          const row = rows.find((each) => each.id === id);
          if (row && row.kind !== "place") keep(id, !row.open);
        }}
        onToggleEmpty={(id) => {
          const shown = folds.isOpen(emptyKey(id), false);
          keep(emptyKey(id), !shown);
          const group = groups.find((each) => each.id === id);
          if (!shown || !group) return;
          const forgotten = new Set(
            group.places.map((place) => placeRowId(group, place)),
          );
          const others = (rows: ReadonlySet<string>) =>
            new Set([...rows].filter((row) => !forgotten.has(row)));
          setStays({
            scope,
            staying: { kept: others(staying.kept), held: others(staying.held) },
          });
        }}
        register={register}
      >
        {loading && (
          <div aria-busy className="grid gap-3.5 px-3.5 pt-5">
            {Array.from({ length: 6 }, (_, index) => (
              <Skeleton key={index} className="h-3 w-3/5" />
            ))}
          </div>
        )}
        {found.map(({ source, places: { notice } }) => (
          <Fragment key={source}>
            {notice && (
              <div className="mt-3 border-t border-border-subtle pt-1.5">
                {notice}
              </div>
            )}
          </Fragment>
        ))}
      </PlaceList>
    </div>
  );
}
