import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { Minus, type LucideIcon } from "lucide-react";
import type { OwnedObject } from "@twigo/protocol";
import { cn, StatusLabel } from "@twigo/ui";
import { CAPTIONS, HEALTH_TONE } from "../../list/items";
import { Age } from "../values";
import { Cut } from "./Cut";
import type { TreeCard } from "./model";

export type CardNode = Node<
  {
    card: TreeCard;
    icon: LucideIcon;
    namespace: string | undefined;
    /** Whether the canvas's one tab stop is here. */
    tabbable: boolean;
    /** All the node shows, and its place: the same while it reads the same. */
    read: string;
  },
  "card"
>;

/** The node under a card, opaque over the canvas's dots; the card's own fills lie on it. */
export const GROUND = "rounded-lg bg-card shadow-sm";

const CARD =
  "flex size-full items-center gap-2.5 rounded-lg pr-4 pl-3 text-left outline-none focus-visible:shadow-[var(--focus-ring)]";
const TILE = "flex size-7 shrink-0 items-center justify-center rounded-md";

/** A card whose object is not well stands out as its row in a list does. */
const TROUBLE =
  "bg-(--band) shadow-[inset_0_0_0_1px_color-mix(in_oklab,var(--edge)_55%,transparent)]";
const TROUBLE_ICON = { error: "text-error", warn: "text-warn-foreground" };

function trouble(card: TreeCard) {
  const health = card.role === "owned" ? card.owned.health : null;
  const tone = health && HEALTH_TONE[health];
  return tone === "error" || tone === "warn" ? tone : undefined;
}

/** An object of the tree: its name, kind, age and state. */
export function Card({ data }: NodeProps<CardNode>) {
  const { card, icon: Icon, namespace, tabbable } = data;
  const { target } = card;
  const tone = trouble(card);
  const content = (
    <>
      <span
        className={cn(
          TILE,
          card.role === "root"
            ? "bg-brand/20 text-brand"
            : tone
              ? ["bg-(--edge)/16", TROUBLE_ICON[tone]]
              : "bg-well text-support",
        )}
      >
        <Icon aria-hidden className="size-4" />
      </span>
      <span className="flex min-w-0 flex-1 flex-col">
        <span className="flex items-baseline gap-2">
          <span
            className={cn(
              "ident flex min-w-0 text-label",
              card.role === "root"
                ? "font-semibold text-strong"
                : "text-content",
            )}
          >
            <Cut text={target.name} />
          </span>{" "}
          {card.role === "owned" && (
            <span className="ml-auto shrink-0 text-2xs text-support">
              <Age at={card.owned.created} />
            </span>
          )}
        </span>{" "}
        <About card={card} namespace={namespace} />
      </span>
    </>
  );
  const shared = {
    "data-card": card.id,
    tabIndex: tabbable ? 0 : -1,
    title: `${target.kind} ${target.name}`,
  };
  return (
    <>
      <Handle
        type="target"
        position={Position.Left}
        isConnectable={false}
        className="opacity-0"
      />
      {card.role === "root" ? (
        <div
          {...shared}
          aria-current="page"
          className={cn(
            CARD,
            "bg-brand/10 shadow-[inset_0_0_0_1.5px_color-mix(in_oklab,var(--brand)_70%,transparent)]",
          )}
        >
          {content}
        </div>
      ) : (
        <button
          {...shared}
          type="button"
          data-tone={tone}
          className={cn(
            CARD,
            "hover:bg-(image:--row-hover-layer)",
            tone ? TROUBLE : "shadow-[inset_0_0_0_1px_var(--input)]",
          )}
        >
          {content}
        </button>
      )}
      {card.role !== "root" && card.children > 0 && <Fold card={card} />}
      <Handle
        type="source"
        position={Position.Right}
        isConnectable={false}
        className="opacity-0"
      />
    </>
  );
}

/** Its kind, and what is known of it beside. */
function About({
  card,
  namespace,
}: {
  card: TreeCard;
  namespace: string | undefined;
}) {
  return (
    <span className="flex min-w-0 items-center gap-2 text-2xs text-support">
      <span className="min-w-0 truncate">{card.target.kind}</span>{" "}
      {namespace !== undefined && (
        <span className="min-w-0">
          <Cut text={namespace} />
        </span>
      )}{" "}
      {card.role === "owner" && card.controller && (
        <span className="ml-auto shrink-0">controller</span>
      )}
      {card.role === "owned" && <State {...card.owned} />}
    </span>
  );
}

/** Its state in its list's words, where that list says one. */
function State({ health, status }: OwnedObject) {
  const word = status ?? (health && CAPTIONS[health]);
  if (!word) return null;
  return (
    <span className="ml-auto flex max-w-4/5 shrink-0">
      {health ? (
        <StatusLabel tone={HEALTH_TONE[health]}>{word}</StatusLabel>
      ) : (
        <span className="truncate">{word}</span>
      )}
    </span>
  );
}

/** Folds or opens what the card owns, on the line its edges leave from. */
function Fold({ card }: { card: TreeCard }) {
  const { name } = card.target;
  return (
    <button
      type="button"
      tabIndex={-1}
      data-fold={card.id}
      aria-expanded={!card.folded}
      {...(!card.folded && { "aria-label": `Fold what ${name} owns` })}
      title={card.folded ? `Show what ${name} owns` : `Fold what ${name} owns`}
      className="nopan absolute top-1/2 left-full -ml-2.5 flex h-4.5 min-w-4.5 -translate-y-1/2 items-center justify-center rounded-sm bg-popover px-1 text-2xs text-content tabular-nums shadow-[0_0_0_1px_var(--input)] outline-none hover:bg-(image:--row-hover-layer) focus-visible:shadow-[var(--focus-ring)]"
    >
      {card.folded ? (
        <>
          +{card.children}
          <span className="sr-only"> owned by {name}</span>
        </>
      ) : (
        <Minus aria-hidden className="size-3" />
      )}
    </button>
  );
}
