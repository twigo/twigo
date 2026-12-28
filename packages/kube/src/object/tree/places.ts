import { Graph, layout } from "@dagrejs/dagre";
import type { TreeShape } from "./model";

/** Argo CD's card and spacing, v3.6.7, application-resource-tree.tsx. */
export const CARD = { width: 282, height: 52 };
const SPACING = { rankdir: "LR", nodesep: 25, ranksep: 80 } as const;

/** Twigo's smallest text, 11 px, is 10 px at this zoom, the least it reads at. */
export const READABLE_ZOOM = 0.9;
const MARGIN = 16;

export interface Point {
  readonly x: number;
  readonly y: number;
}

/**
 * Each card's top left corner, the open object's at the origin, so that what
 * comes and goes around it leaves it where it is on screen.
 */
export function places(
  ids: readonly string[],
  edges: TreeShape["edges"],
  root: string,
): ReadonlyMap<string, Point> {
  const graph = new Graph();
  graph.setGraph({ ...SPACING });
  graph.setDefaultEdgeLabel(() => ({}));
  for (const id of ids) graph.setNode(id, { ...CARD });
  for (const [from, to] of edges) if (from !== to) graph.setEdge(from, to);
  // The heuristic reorders cards to cross fewer edges, which moves them as
  // others come and go; without it they stand in the core's order.
  layout(graph, { disableOptimalOrderHeuristic: true });
  const at = (id: string): Point => graph.node(id) as Point;
  const origin = at(root);
  return new Map(
    ids.map((id) => {
      const { x, y } = at(id);
      return [id, { x: x - origin.x, y: y - origin.y }];
    }),
  );
}

export interface Viewport {
  readonly x: number;
  readonly y: number;
  readonly zoom: number;
}

export interface Size {
  readonly width: number;
  readonly height: number;
}

/**
 * The first view of a tree: all of it where that leaves its text readable,
 * else the open object, as near the middle as leaves no empty space past the
 * tree's edge.
 */
export function openingView(
  at: ReadonlyMap<string, Point>,
  root: string,
  size: Size,
): Viewport {
  const all = [...at.values()];
  const xs = all.map(({ x }) => x);
  const ys = all.map(({ y }) => y);
  const [left, top] = [Math.min(...xs), Math.min(...ys)];
  const width = Math.max(...xs) + CARD.width - left;
  const height = Math.max(...ys) + CARD.height - top;
  const fits = Math.min(
    (size.width - 2 * MARGIN) / width,
    (size.height - 2 * MARGIN) / height,
  );
  const zoom = Math.min(1, Math.max(READABLE_ZOOM, fits));
  const open = at.get(root) ?? { x: 0, y: 0 };
  const along = (
    room: number,
    start: number,
    length: number,
    middle: number,
  ) => {
    if (length * zoom <= room - 2 * MARGIN)
      return (room - length * zoom) / 2 - start * zoom;
    const least = room - MARGIN - (start + length) * zoom;
    const most = MARGIN - start * zoom;
    return Math.min(most, Math.max(least, room / 2 - middle * zoom));
  };
  return {
    zoom,
    x: along(size.width, left, width, open.x + CARD.width / 2),
    y: along(size.height, top, height, open.y + CARD.height / 2),
  };
}

/** The view moved by the least that shows the whole card, or the same one. */
export function shows(view: Viewport, card: Point, size: Size): Viewport {
  const along = (offset: number, room: number, at: number, length: number) => {
    const start = at * view.zoom + offset;
    const end = start + length * view.zoom;
    if (start < MARGIN) return offset + MARGIN - start;
    if (end > room - MARGIN)
      return offset - Math.min(end - room + MARGIN, start - MARGIN);
    return offset;
  };
  const x = along(view.x, size.width, card.x, CARD.width);
  const y = along(view.y, size.height, card.y, CARD.height);
  return x === view.x && y === view.y ? view : { ...view, x, y };
}
