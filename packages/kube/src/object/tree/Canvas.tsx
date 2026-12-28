import "@xyflow/react/dist/base.css";
import {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  type FocusEvent,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
} from "react";
import {
  Background,
  MarkerType,
  ReactFlow,
  ReactFlowProvider,
  useReactFlow,
  useViewportStore,
  type Edge,
  type NodeTypes,
} from "@xyflow/react";
import { Hexagon, Maximize, Minus, Plus } from "lucide-react";
import type { ObjectRef, Resource } from "@twigo/protocol";
import { IconButton } from "@twigo/ui";
import { kindIcon } from "../../kinds";
import { refResource } from "../useObject";
import { Card, GROUND, STACK, type CardNode } from "./Card";
import { counted, type TreeCard, type TreeShape } from "./model";
import {
  CARD,
  openingView,
  places,
  shows,
  type Point,
  type Size,
  type Viewport,
} from "./places";

const NODES: NodeTypes = { card: Card };
const [MIN_ZOOM, MAX_ZOOM] = [0.05, 1.5];
const ORIGIN: Point = { x: 0, y: 0 };

export interface CanvasProps {
  shape: TreeShape;
  /** The open object's card. */
  root: string;
  label: string;
  resources: readonly Resource[];
  /** Whether cards say their namespace: the open object has none to share. */
  showsNamespace: boolean;
  /** Each kind of the tree has been read or refused. */
  listed: boolean;
  /** Where the person last looked, which the canvas opens at. */
  kept: Viewport | undefined;
  onLook: (view: Viewport) => void;
  onOpen: (target: ObjectRef) => void;
  onFold: (id: string, folded: boolean) => void;
  /** The toolbar's own buttons, after those of the zoom. */
  children: ReactNode;
}

/**
 * `next`, with each node of the last render that reads the same kept in its
 * place: React Flow draws again only the nodes that are new objects.
 */
function useKept(next: CardNode[]): CardNode[] {
  const [kept, setKept] = useState(next);
  const was = new Map(kept.map((node) => [node.id, node]));
  const nodes = next.map((node) => {
    const old = was.get(node.id);
    return old?.data.read === node.data.read && old.data.icon === node.data.icon
      ? old
      : node;
  });
  if (nodes.length !== kept.length || nodes.some((node, i) => node !== kept[i]))
    setKept(nodes);
  return nodes;
}

export default function Canvas(props: CanvasProps) {
  const [size, setSize] = useState<Size>();
  const measure = useCallback((element: HTMLDivElement | null) => {
    if (element)
      setSize(
        (was) =>
          was ?? {
            width: element.clientWidth,
            height: element.clientHeight,
          },
      );
  }, []);
  return (
    <div ref={measure} className="relative h-full">
      {size && (
        <ReactFlowProvider>
          <Flow {...props} size={size} />
        </ReactFlowProvider>
      )}
    </div>
  );
}

function Flow({
  shape,
  root,
  label,
  resources,
  showsNamespace,
  listed,
  kept,
  size,
  onLook,
  onOpen,
  onFold,
  children,
}: CanvasProps & { size: Size }) {
  const flow = useReactFlow();
  const width = useViewportStore((state) => state.width) || size.width;
  const height = useViewportStore((state) => state.height) || size.height;
  // Places move only as cards or edges come and go.
  const key = JSON.stringify([shape.cards.map(({ id }) => id), shape.edges]);
  const at = useMemo(() => {
    const [ids, edges] = JSON.parse(key) as [string[], TreeShape["edges"]];
    return places(ids, edges, root);
  }, [key, root]);
  const [initial] = useState(() => kept ?? openingView(at, root, size));

  // Until the person moves it, the view is the opening one: it follows the
  // cards while they are first read, and the tab's size, never a live change.
  const theirs = useRef(kept !== undefined);
  const opened = useRef<Size & { listed: boolean }>(undefined);
  useEffect(() => {
    if (theirs.current || !flow.viewportInitialized) return;
    const was = opened.current;
    if (was?.listed && was.width === width && was.height === height) return;
    opened.current = { width, height, listed: listed || !!was?.listed };
    void flow.setViewport(openingView(at, root, { width, height }));
  }, [flow, at, root, listed, width, height]);

  const [focused, setFocused] = useState(root);
  const current = shape.cards.some(({ id }) => id === focused) ? focused : root;
  const area = useRef<HTMLDivElement>(null);

  // What the person folds or opens stays where it is on screen.
  const held = useRef<{ id: string; at: Point }>(undefined);
  const fold = ({ id, folded }: TreeCard) => {
    theirs.current = true;
    held.current = { id, at: at.get(id) ?? ORIGIN };
    onFold(id, !folded);
  };
  useLayoutEffect(() => {
    const was = held.current;
    const now = was && at.get(was.id);
    held.current = undefined;
    if (!was || !now) return;
    const view = flow.getViewport();
    void flow.setViewport({
      x: view.x + (was.at.x - now.x) * view.zoom,
      y: view.y + (was.at.y - now.y) * view.zoom,
      zoom: view.zoom,
    });
  }, [flow, at]);

  const element = (id: string) =>
    [
      ...(area.current?.querySelectorAll<HTMLElement>("[data-card]") ?? []),
    ].find((card) => card.dataset.card === id);
  /** The id of the card that `target` is, if it is one of this canvas. */
  const cardOf = (target: EventTarget | null) =>
    target instanceof HTMLElement && area.current?.contains(target)
      ? target.dataset.card
      : undefined;

  // A card that goes while it has the focus leaves it to the open object's.
  // React Flow takes it off the page only after this.
  useLayoutEffect(() => {
    if (current !== focused && cardOf(document.activeElement) !== undefined)
      element(current)?.focus({ preventScroll: true });
  });

  const reveal = (id: string) => {
    theirs.current = true;
    const view = flow.getViewport();
    const next = shows(view, at.get(id) ?? ORIGIN, { width, height });
    if (next !== view) void flow.setViewport(next);
  };
  const focus = (id: string) => {
    element(id)?.focus({ preventScroll: true });
    reveal(id);
  };

  const onKeyDown = (event: KeyboardEvent) => {
    if (event.metaKey || event.ctrlKey || event.altKey) return;
    const from = (event.target as HTMLElement).dataset.card;
    const card = shape.cards.find(({ id }) => id === from);
    if (!card) return;
    const { x } = at.get(card.id) ?? ORIGIN;
    const downward = (ids: readonly string[]) =>
      [...ids].sort((a, b) => (at.get(a)?.y ?? 0) - (at.get(b)?.y ?? 0));
    let to: string | undefined;
    if (event.key === "ArrowLeft")
      to = downward(
        shape.edges
          .filter(([, end]) => end === card.id)
          .map(([start]) => start),
      )[0];
    else if (event.key === "ArrowRight" && !card.folded)
      to = downward(
        shape.edges
          .filter(([start]) => start === card.id)
          .map(([, end]) => end),
      )[0];
    else if (event.key === "ArrowUp" || event.key === "ArrowDown") {
      const column = downward(
        shape.cards.map(({ id }) => id).filter((id) => at.get(id)?.x === x),
      );
      const step = event.key === "ArrowUp" ? -1 : 1;
      to = column[column.indexOf(card.id) + step];
    } else if (
      (event.key === "ArrowRight" || event.key === " ") &&
      card.role !== "root" &&
      card.children > 0
    )
      fold(card);
    else return;
    event.preventDefault();
    event.stopPropagation();
    if (to !== undefined) focus(to);
  };

  // The window that loses the focus leaves it with the card, and gives it back.
  const away = useRef(false);
  const onBlur = (event: FocusEvent) => {
    away.current = event.target === document.activeElement;
  };
  const onFocus = (event: FocusEvent) => {
    const back = away.current;
    away.current = false;
    const id = cardOf(event.target);
    if (id === undefined) return;
    // Tab may land on a card the person panned away from.
    if (
      !back &&
      cardOf(event.relatedTarget) === undefined &&
      event.target.matches(":focus-visible")
    )
      reveal(id);
    setFocused(id);
  };

  // One handler for every card, so that a node changes only with what it shows.
  const onClick = (event: MouseEvent) => {
    const element = (event.target as Element).closest<HTMLElement>(
      "[data-card], [data-fold]",
    );
    const id = element?.dataset.card ?? element?.dataset.fold;
    const card = shape.cards.find((card) => card.id === id);
    if (!card) return;
    if (element?.dataset.fold !== undefined || card.role === "stack")
      fold(card);
    else if (card.role !== "root") onOpen(card.target);
  };

  const nodes = useKept(
    shape.cards.map((card): CardNode => {
      const resource = refResource(resources, card.target);
      const position = at.get(card.id) ?? ORIGIN;
      const name =
        card.role === "stack"
          ? counted(resources, card.target, card.children)
          : card.target.name;
      const namespace =
        showsNamespace && card.role === "owned"
          ? (card.target.namespace ?? undefined)
          : undefined;
      const tabbable = card.id === current;
      return {
        id: card.id,
        type: "card",
        position,
        className: card.role === "stack" && card.folded ? STACK : GROUND,
        ...CARD,
        data: {
          card,
          name,
          icon: resource ? kindIcon(resource.gvr) : Hexagon,
          namespace,
          tabbable,
          read: JSON.stringify([position, card, name, namespace, tabbable]),
        },
        style: { pointerEvents: "all" },
        domAttributes: { "aria-roledescription": undefined },
      };
    }),
  );
  const edges = useMemo(() => {
    const [, ends] = JSON.parse(key) as [string[], TreeShape["edges"]];
    return ends.map(
      ([source, target]): Edge & { pathOptions: { borderRadius: number } } => ({
        id: `${source}>${target}`,
        source,
        target,
        type: "smoothstep",
        pathOptions: { borderRadius: 10 },
        markerEnd: {
          type: MarkerType.ArrowClosed,
          color: "var(--quiet)",
          width: 14,
          height: 14,
        },
        domAttributes: { "aria-hidden": true },
      }),
    );
  }, [key]);

  // The dots and the arrows are found in the page by it, and two trees may be open.
  const id = useId();
  const zoom = (by: () => Promise<boolean>) => () => {
    theirs.current = true;
    void by();
  };
  return (
    <div
      ref={area}
      className="size-full"
      onClick={onClick}
      onKeyDown={onKeyDown}
      onFocus={onFocus}
      onBlur={onBlur}
    >
      <ReactFlow
        id={id}
        aria-label={label}
        className="[--xy-background-color:transparent] [--xy-edge-stroke:var(--quiet)]"
        nodes={nodes}
        edges={edges}
        nodeTypes={NODES}
        defaultViewport={initial}
        minZoom={MIN_ZOOM}
        maxZoom={MAX_ZOOM}
        panOnScroll
        panOnScrollSpeed={1}
        zoomOnScroll={false}
        zoomOnDoubleClick={false}
        paneDragThreshold={3}
        nodesDraggable={false}
        nodesConnectable={false}
        nodesFocusable={false}
        edgesFocusable={false}
        elementsSelectable={false}
        disableKeyboardA11y
        deleteKeyCode={null}
        selectionKeyCode={null}
        multiSelectionKeyCode={null}
        panActivationKeyCode={null}
        proOptions={{ hideAttribution: true }}
        onMoveStart={(event) => {
          if (event) theirs.current = true;
        }}
        onMoveEnd={(_, view) => {
          if (theirs.current) onLook(view);
        }}
      >
        <Background gap={20} size={2} color="var(--canvas-dot)" />
      </ReactFlow>
      <div className="absolute top-2 right-2 flex gap-0.5 rounded-lg bg-popover p-0.5 shadow-md">
        <IconButton
          icon={Minus}
          label="Zoom out"
          onClick={zoom(() => flow.zoomOut())}
        />
        <IconButton
          icon={Plus}
          label="Zoom in"
          onClick={zoom(() => flow.zoomIn())}
        />
        <IconButton
          icon={Maximize}
          label="Fit the tree"
          onClick={zoom(() => flow.fitView({ padding: "16px", maxZoom: 1 }))}
        />
        {children}
      </div>
    </div>
  );
}
