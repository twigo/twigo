import { useEffect } from "react";
import { render } from "@testing-library/react";
import type { Resource } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import type { Folds, Places, Workbench } from "@twigo/workbench";
import { inWorkbench } from "@twigo/workbench/testing";

export const AS_SHIPPED: Folds = { isOpen: (_group, byDefault) => byDefault };

export const toggled = (...groups: readonly string[]): Folds => ({
  isOpen: (group, byDefault) =>
    groups.includes(group) ? !byDefault : byDefault,
});

export const kind = (
  name: string,
  group: string,
  resource: string,
  shortNames: string[] = [],
  namespaced = true,
): Resource => ({
  gvr: { group, version: "v1", resource },
  kind: name,
  singular: name.toLowerCase(),
  shortNames,
  namespaced,
  subresources: [],
});

export function discovering(resources: readonly Resource[]): FakeBackend {
  const fake = createFake();
  fake.reply("resources_watch", (space, stream) => {
    stream.push({
      state: "ready",
      cluster: `https://${space}.example:6443`,
      resources: [...resources],
    });
    return null;
  });
  return fake;
}

interface Reading {
  readonly space: string;
  readonly folds: Folds;
}

/** What a source says, read as the side bar reads it: mounted anew for another space. */
export function renderPlaces(
  workbench: Workbench,
  id: string,
  space = "prod-eu",
  folds: Folds = AS_SHIPPED,
) {
  const source = workbench.views.places().find((each) => each.id === id);
  if (!source) throw new Error(`no source ${id}`);
  const result: { current: Places } = { current: { groups: [] } };
  function Reader(reading: Reading) {
    const places = source?.usePlaces(reading.space, reading.folds);
    useEffect(() => {
      if (places) result.current = places;
    });
    return null;
  }
  const reader = (reading: Reading) => (
    <Reader key={reading.space} {...reading} />
  );
  const { rerender, unmount } = render(reader({ space, folds }), {
    wrapper: inWorkbench(workbench),
  });
  return {
    result,
    rerender: (reading: Reading) => {
      rerender(reader(reading));
    },
    unmount,
  };
}
