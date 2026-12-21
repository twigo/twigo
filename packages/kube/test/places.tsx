import { renderHook } from "@testing-library/react";
import type { Resource } from "@twigo/protocol";
import { createFake, type FakeBackend } from "@twigo/protocol/testing";
import type { Folds, Workbench } from "@twigo/workbench";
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

export function renderPlaces(
  workbench: Workbench,
  id: string,
  space = "prod-eu",
  folds: Folds = AS_SHIPPED,
) {
  const source = workbench.views.places().find((each) => each.id === id);
  if (!source) throw new Error(`no source ${id}`);
  return renderHook(
    (props: { space: string; folds: Folds }) =>
      source.usePlaces(props.space, props.folds),
    {
      initialProps: { space, folds },
      wrapper: inWorkbench(workbench),
    },
  );
}
