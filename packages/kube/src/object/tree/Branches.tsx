import { useState } from "react";
import { ChevronRight } from "lucide-react";
import type { ObjectRef, Resource } from "@twigo/protocol";
import { cn, useClientWidth, useTreeCursor } from "@twigo/ui";
import { useListRegistration } from "@twigo/workbench";
import { HEALTH_TONE } from "../../list/items";
import { Age } from "../values";
import { Cut } from "./Cut";
import { faceOf, TROUBLE_ICON, troubleOf, type Branch } from "./model";
import { State } from "./State";

/** The keys of the list around them act on its row, not on a branch. */
const KEYS = { "resource.selected": false, listMarked: false };

/** How far a level stands in, and where the line of the level above it runs. */
const INDENT = 18;
const LINE = 17;
/** The width from which rows have room for an age. */
const AGES_FROM = 360;

/** The tree as rows, each under its owner and a step to its right, for a place too narrow for the canvas. */
export function Branches({
  branches,
  root,
  label,
  resources,
  showsNamespace,
  onOpen,
  onFold,
}: {
  branches: readonly Branch[];
  /** The open object's row. */
  root: string;
  label: string;
  resources: readonly Resource[];
  /** Whether rows say their namespace: the open object has none to share. */
  showsNamespace: boolean;
  onOpen: (target: ObjectRef) => void;
  onFold: (id: string, folded: boolean) => void;
}) {
  const register = useListRegistration(KEYS, ["peek", "filter"]);
  const rows = branches.map(({ card, parent }) => ({
    id: card.id,
    parent,
    open:
      card.role === "root" || card.children === 0 ? undefined : !card.folded,
    card,
  }));
  const fold = (id: string) => {
    const row = rows.find((each) => each.id === id);
    if (row?.open !== undefined) onFold(id, row.open);
  };
  const activate = ({ card }: { card: Branch["card"] }) => {
    if (card.role === "stack") fold(card.id);
    else if (card.role !== "root") onOpen(card.target);
  };
  const [box, setBox] = useState<HTMLElement | null>(null);
  const aged = useClientWidth(box) >= AGES_FROM;
  const { at, moveTo, rowId, tree } = useTreeCursor({
    rows,
    start: rows.findIndex(({ id }) => id === root),
    onActivate: activate,
    onToggle: fold,
    register,
  });
  return (
    <div ref={setBox}>
      <div {...tree} aria-label={label} className="group/tree outline-none">
        {branches.map(({ card, depth }, index) => (
          <Row
            key={card.id}
            id={rowId(index)}
            card={card}
            depth={depth}
            face={faceOf(card, resources, showsNamespace)}
            aged={aged}
            cursor={index === at}
            onClick={() => {
              moveTo(index);
              activate({ card });
            }}
            onFold={() => {
              moveTo(index);
              fold(card.id);
            }}
          />
        ))}
      </div>
    </div>
  );
}

function Row({
  id,
  card,
  depth,
  face: { name, icon: Icon, namespace },
  aged,
  cursor,
  onClick,
  onFold,
}: {
  id: string;
  card: Branch["card"];
  depth: number;
  face: ReturnType<typeof faceOf>;
  aged: boolean;
  cursor: boolean;
  onClick: () => void;
  onFold: () => void;
}) {
  const { role, target } = card;
  const health = troubleOf(card);
  const folds = role !== "root" && card.children > 0;
  return (
    <div
      id={id}
      role="treeitem"
      aria-level={depth + 1}
      aria-expanded={folds ? !card.folded : undefined}
      aria-current={role === "root" ? "page" : undefined}
      data-tone={health ? HEALTH_TONE[health] : undefined}
      title={role === "stack" ? name : `${target.kind} ${name}`}
      onClick={onClick}
      className={cn(
        "relative isolate flex h-7 items-center gap-1.5 pr-2 text-label select-none before:absolute before:inset-0 before:-z-10 before:rounded-md",
        role === "root"
          ? "before:bg-brand/10"
          : cn(
              "hover:before:bg-(image:--row-hover-layer)",
              health && "before:bg-(--band)",
            ),
        cursor &&
          "group-focus/tree:before:bg-selected group-focus/tree:before:bg-none",
      )}
      style={{ paddingLeft: 8 + depth * INDENT }}
    >
      {Array.from({ length: depth }, (_, level) => (
        <span
          key={level}
          aria-hidden
          className="absolute inset-y-0 w-px bg-border"
          style={{ left: LINE + level * INDENT }}
        />
      ))}
      <span
        aria-hidden
        className="flex size-4.5 shrink-0 items-center justify-center rounded-sm text-support hover:text-content"
        {...(folds && {
          onClick: (event) => {
            event.stopPropagation();
            onFold();
          },
        })}
      >
        {folds && (
          <ChevronRight
            className={cn("size-3.5", !card.folded && "rotate-90")}
          />
        )}
      </span>
      <Icon
        aria-hidden
        className={cn(
          "size-3.5 shrink-0",
          role === "root"
            ? "text-brand"
            : health
              ? TROUBLE_ICON[health]
              : "text-support",
        )}
      />
      {/* The name gives way first, down to its two ends, and then the kind. */}
      <span
        className={cn(
          "flex max-w-max flex-[1_1_0]",
          role !== "stack" && "ident",
          role === "root" ? "font-semibold text-strong" : "text-content",
        )}
      >
        <Cut text={name} />
      </span>{" "}
      {role !== "stack" && (
        <span className="min-w-0 truncate text-2xs text-support">
          {target.kind}
        </span>
      )}{" "}
      {namespace !== undefined && (
        <span className="min-w-0 text-2xs text-support">
          <Cut text={namespace} />
        </span>
      )}{" "}
      <span className="ml-auto flex max-w-1/2 shrink-0 gap-2 pl-1 text-2xs text-support">
        {role === "owner" && card.controller && "controller"}
        {role === "stack" && <State health={card.health} status={null} />}
        {role === "owned" && (
          <>
            <State {...card.owned} />{" "}
            {aged && (
              <span className="min-w-8 shrink-0 text-right">
                <Age at={card.owned.created} />
              </span>
            )}
          </>
        )}
      </span>
    </div>
  );
}
