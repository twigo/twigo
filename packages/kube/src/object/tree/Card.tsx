import { Handle, Position, type Node, type NodeProps } from "@xyflow/react";
import { Minus, type LucideIcon } from "lucide-react";
import { cn, StatusLabel } from "@twigo/ui";
import { CAPTIONS, HEALTH_TONE } from "../../list/items";
import { Age } from "../values";
import { Cut } from "./Cut";
import type { TreeCard } from "./model";

export type CardNode = Node<
  {
    card: TreeCard;
    icon: LucideIcon;
    word: string;
    namespace: string | undefined;
    /** Whether the canvas's one tab stop is here. */
    tabbable: boolean;
    /** All the node shows, and its place: the same while it reads the same. */
    read: string;
  },
  "card"
>;

const CARD =
  "flex size-full items-center gap-1 rounded-lg pr-3 text-left outline-none focus-visible:shadow-[var(--focus-ring)]";

/** An object of the tree, after Argo CD's card: its kind, name and state. */
export function Card({ data }: NodeProps<CardNode>) {
  const { card, icon: Icon, word, namespace, tabbable } = data;
  const { target } = card;
  const content = (
    <>
      <span
        role="img"
        aria-label={target.kind}
        className="flex w-16 shrink-0 flex-col items-center px-0.5 text-support"
      >
        <Icon className="size-4.5" />
        <span className="w-full truncate text-center text-2xs">{word}</span>
      </span>{" "}
      <span className="flex min-w-0 flex-1 flex-col">
        <span
          className={cn(
            "ident flex text-label",
            card.role === "root" ? "font-semibold text-strong" : "text-content",
          )}
        >
          <Cut text={target.name} />
        </span>{" "}
        <State card={card} namespace={namespace} />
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
            "bg-selected shadow-[inset_0_0_0_1.5px_var(--quiet)]",
          )}
        >
          {content}
        </div>
      ) : (
        <button
          {...shared}
          type="button"
          className={cn(
            CARD,
            "bg-card shadow-[inset_0_0_0_1px_var(--border)] hover:bg-(image:--row-hover-layer)",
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

/** Its state in its list's words, where that list says one, and its age. */
function State({
  card,
  namespace,
}: {
  card: TreeCard;
  namespace: string | undefined;
}) {
  if (card.role === "owner")
    return (
      card.controller && (
        <span className="text-2xs text-support">controller</span>
      )
    );
  if (card.role === "root") return null;
  const { health, status, created } = card.owned;
  const word = status ?? (health && CAPTIONS[health]);
  return (
    <span className="flex min-w-0 items-center gap-2 text-2xs text-support">
      {health ? (
        <StatusLabel tone={HEALTH_TONE[health]}>{word}</StatusLabel>
      ) : (
        word && <span className="truncate">{word}</span>
      )}{" "}
      {namespace !== undefined && (
        <span className="min-w-0">
          <Cut text={namespace} />
        </span>
      )}{" "}
      <span className="ml-auto shrink-0">
        <Age at={created} />
      </span>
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
