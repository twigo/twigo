import { renderHook } from "@testing-library/react";
import type { Folds, Places, Workbench } from "@twigo/workbench";
import { inWorkbench } from "@twigo/workbench/testing";

export const AS_SHIPPED: Folds = { isOpen: (_group, byDefault) => byDefault };

export const toggled = (...groups: readonly string[]): Folds => ({
  isOpen: (group, byDefault) =>
    groups.includes(group) ? !byDefault : byDefault,
});

export function renderPlaces(
  workbench: Workbench,
  id: string,
  space = "prod-eu",
  folds: Folds = AS_SHIPPED,
) {
  const source = workbench.views.places().find((each) => each.id === id);
  if (!source) throw new Error(`no source ${id}`);
  return renderHook(
    (props: { space: string; folds: Folds }): Places =>
      source.usePlaces(props.space, props.folds),
    { wrapper: inWorkbench(workbench), initialProps: { space, folds } },
  );
}
