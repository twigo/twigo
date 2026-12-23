import {
  createContext,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useState,
} from "react";
import { flushSync } from "react-dom";
import {
  Orientation,
  type DockviewApi,
  type DockviewGroupPanel,
  type SerializedDockview,
} from "dockview-react";

type Grid = SerializedDockview["grid"];
type Node = Grid["root"];

/**
 * The groups that stand along the top edge of a dock's grid, from left to
 * right: all the children of a branch that lays them side by side, and only
 * the first of one that stacks them. The grid says how its root lies, and
 * each level below lies the other way.
 */
export function topGroups({
  root,
  orientation,
}: Pick<Grid, "root" | "orientation">): readonly string[] {
  return along(root, orientation === Orientation.HORIZONTAL);
}

function along({ data }: Node, sideBySide: boolean): readonly string[] {
  if (!Array.isArray(data)) return [data.id];
  return (sideBySide ? data : data.slice(0, 1)).flatMap((child) =>
    along(child, !sideBySide),
  );
}

/** The groups along a dock's top, and whether the dock stands at the window's top. */
interface DockTop {
  readonly groups: readonly string[];
  readonly atTop: boolean;
}

export const DockTopContext = createContext<DockTop>({
  groups: [],
  atTop: false,
});

/** What lays each mounted dock out at the size of its place, for `Shell`, which changes the size in a commit of its own. */
export type Docks = Set<() => void>;

/** The strips of a dock's groups, which carry the tabs. */
export const STRIP = ".dv-tabs-and-actions-container";

/** The row that holds `part`: a group's strip, or the window's top row with no tabs. */
export const rowOf = (part: HTMLElement | null): HTMLElement | null =>
  part?.closest<HTMLElement>(`${STRIP}, [data-top]`) ?? null;

/** What a group's strip starts with, before its tabs. */
export const startOf = (strip: HTMLElement | null): HTMLElement | null =>
  strip?.querySelector<HTMLElement>(".dv-pre-actions-container") ?? null;

function mark(dock: DockviewApi, groups: readonly string[]) {
  for (const { id, element } of dock.groups) {
    const strip = element.querySelector<HTMLElement>(`:scope > ${STRIP}`);
    if (!strip) continue;
    const onTop = groups.includes(id);
    strip.toggleAttribute("data-top", onTop);
    if (onTop) strip.dataset.tauriDragRegion = "deep";
    else delete strip.dataset.tauriDragRegion;
  }
}

/**
 * Which strips of a dock are the window's top row (ARCHITECTURE 4.1), followed
 * as its groups move. Each is marked for `styles.css` and drags the window.
 * `begin` takes a dock just made, whose first frame comes before its state.
 */
export function useDockTop(
  api: DockviewApi | undefined,
  atTop: boolean,
): { top: DockTop; begin: (dock: DockviewApi) => void } {
  const [groups, setGroups] = useState<readonly string[]>([]);
  const begin = (dock: DockviewApi) => {
    const first = topGroups(dock.toJSON().grid);
    mark(dock, atTop ? first : []);
    setGroups(first);
  };
  useEffect(() => {
    if (!api) return;
    let shown = topGroups(api.toJSON().grid);
    const moved = api.onDidLayoutChange(() => {
      const next = topGroups(api.toJSON().grid);
      if (next.join() === shown.join()) return;
      shown = next;
      // What the row starts with moves the tabs, so it comes with the groups'
      // own frame. A resize changes no group: a render inside the delivery that
      // reports one would raise Chrome's "ResizeObserver loop".
      flushSync(() => {
        setGroups(next);
      });
    });
    return () => {
      moved.dispose();
    };
  }, [api]);
  useLayoutEffect(() => {
    if (api) mark(api, atTop ? groups : []);
  }, [api, atTop, groups]);
  const top = useMemo(() => ({ groups, atTop }), [groups, atTop]);
  return { top, begin };
}

/** Where a group stands: at its dock's top right corner, and in the window's top row, at its start and at its end. */
export function useTopPlace({ id }: Pick<DockviewGroupPanel, "id">): {
  readonly corner: boolean;
  readonly onTop: boolean;
  readonly starts: boolean;
  readonly ends: boolean;
} {
  const { groups, atTop } = useContext(DockTopContext);
  const corner = groups[groups.length - 1] === id;
  return {
    corner,
    onTop: atTop && groups.includes(id),
    starts: atTop && groups[0] === id,
    ends: atTop && corner,
  };
}
