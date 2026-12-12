import { useState, type ReactNode } from "react";
import { ChevronDown, ChevronRight, Search } from "lucide-react";
import {
  cn,
  CutInTheMiddle,
  Kbd,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  useWidth,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { scopeWords } from "../spaces/scope";
import { ModeChip, ModeChipCopy } from "./ModeChip";
import { TITLE_FLOOR, TITLE_SEPARATOR } from "./strip";
import { BAR_GAP, titleBarStage, TRAFFIC_LIGHTS } from "./titleBarStage";

const NAME_FLOOR = 28;
const SCOPE_FLOOR = 16;

const BREADCRUMB = "flex items-center gap-0.5";
const GO_TO = "Go to";
const GO_TO_BUTTON =
  "flex h-6 items-center gap-2 rounded-md pr-1 pl-2 text-xs text-support";

/**
 * Where you are (ARCHITECTURE 4.2): the space, its namespace scope and the
 * active editor as a breadcrumb, whose first two crumbs open their pickers
 * and whose last is a fact, and at the right end Go to, which opens quick
 * access. A space with one coloured context tints the bar's left end, as
 * JetBrains tints it with a project's colour, and its mode's chip follows its
 * name (6.4). Where the bar is too narrow Go to folds to its icon and its
 * key, and then the chip folds to its icon. What each takes is measured on
 * hidden copies at their natural size, so that a fold never changes what
 * decides it; the copies stay mounted without a space, and the breadcrumb
 * then takes nothing, whatever its copy last measured.
 */
export function TitleBar() {
  const { spaces, colors, editors } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(colors.changes);
  useChanges(editors.changes);
  const [bar, setBar] = useState<HTMLElement | null>(null);
  const [words, setWords] = useState<HTMLElement | null>(null);
  const [whole, setWhole] = useState<HTMLElement | null>(null);
  const [icon, setIcon] = useState<HTMLElement | null>(null);
  const space = spaces.active;
  const color = space && colors.ofSpace(space);
  const name = space?.contexts.join(" + ") ?? "";
  const namespaces = space ? spaces.state(space.id).namespaces : [];
  const active = editors.active;
  const title =
    active === undefined
      ? undefined
      : (editors.title(active) ??
        editors.resolve(active)?.title(new URL(active)));
  const width = useWidth(bar);
  const crumbs = useWidth(words);
  const { goToFolded, chipFolded } = titleBarStage(width, {
    crumbs: space ? crumbs : 0,
    goTo: useWidth(whole),
    folded: useWidth(icon),
  });
  return (
    // 36 px pairs with trafficLightPosition in tauri.conf.json: change both or neither.
    <header
      ref={setBar}
      data-tauri-drag-region="deep"
      data-color={color}
      style={{
        columnGap: BAR_GAP,
        ...(color && {
          "--twigo-context": `var(--context-${color})`,
          "--twigo-context-ink": `var(--context-${color}-ink)`,
        }),
      }}
      className="twigo-titlebar relative grid h-9 shrink-0 grid-cols-[minmax(0,1fr)_auto] items-center border-b border-border bg-shell px-2"
    >
      <div
        style={{ paddingLeft: TRAFFIC_LIGHTS }}
        className={cn(BREADCRUMB, "min-w-0 overflow-hidden")}
      >
        {space && (
          <Breadcrumb
            name={name}
            namespaces={namespaces}
            title={title}
            chipFolded={chipFolded}
          />
        )}
      </div>
      <GoTo folded={goToFolded} />
      <div
        aria-hidden
        className="invisible absolute top-0 left-0 h-0 overflow-hidden"
      >
        <div
          ref={setWords}
          data-copy="words"
          className={cn(BREADCRUMB, "w-max")}
        >
          {space && (
            <Breadcrumb
              name={name}
              namespaces={namespaces}
              title={title}
              copy
            />
          )}
        </div>
        <div ref={setWhole} data-copy="goTo" className="w-max">
          <div className={GO_TO_BUTTON}>
            <GoToFace folded={false} />
          </div>
        </div>
        <div ref={setIcon} data-copy="goToFolded" className="w-max">
          <div className={GO_TO_BUTTON}>
            <GoToFace folded />
          </div>
        </div>
      </div>
    </header>
  );
}

function Breadcrumb({
  name,
  namespaces,
  title,
  chipFolded = false,
  copy = false,
}: {
  name: string;
  namespaces: readonly string[];
  title: string | undefined;
  chipFolded?: boolean;
  copy?: boolean;
}) {
  const { quickAccess } = useWorkbench();
  const scope = scopeWords(namespaces);
  const opening = (prefix: string) =>
    copy
      ? undefined
      : () => {
          quickAccess.show(prefix);
        };
  return (
    <>
      <Crumb
        label={`Switch space, ${name}`}
        onClick={opening("ctx ")}
        className="font-medium"
      >
        <CutInTheMiddle text={name} floor={NAME_FLOOR} separator={/[:/]/} />
      </Crumb>
      {copy ? <ModeChipCopy /> : <ModeChip folded={chipFolded} />}
      <ChevronRight aria-hidden className="size-3.5 shrink-0 text-quiet" />
      <Crumb
        label={`Select namespace, ${scope.shown}`}
        tooltip={scope.more > 0 ? scope.tooltip : undefined}
        onClick={opening("ns ")}
        className={cn(!copy && "max-w-max flex-1 basis-0")}
      >
        <CutInTheMiddle text={scope.name} floor={SCOPE_FLOOR} separator="-" />
        {scope.more > 0 && (
          <span className="shrink-0 text-label text-support tabular-nums">
            +{scope.more}
          </span>
        )}
      </Crumb>
      {title !== undefined && (
        <>
          <ChevronRight aria-hidden className="size-3.5 shrink-0 text-quiet" />
          <span
            className={cn(
              "flex h-6 items-center px-1.5 text-body font-medium text-strong",
              !copy && "max-w-max flex-1 basis-0",
            )}
          >
            <CutInTheMiddle
              text={title}
              floor={TITLE_FLOOR}
              separator={TITLE_SEPARATOR}
            />
          </span>
        </>
      )}
    </>
  );
}

/** A crumb with no handler is the hidden copy that measures one. */
function Crumb({
  label,
  tooltip,
  onClick,
  className,
  children,
}: {
  label: string;
  /** What hover and focus show, where the crumb says less than its names. */
  tooltip?: string | undefined;
  onClick: (() => void) | undefined;
  className?: string;
  children: ReactNode;
}) {
  const classes = cn(
    "flex h-6 items-center gap-1.5 rounded-md px-1.5 text-body",
    className,
  );
  const face = (
    <>
      {children}
      <ChevronDown aria-hidden className="size-3.5 shrink-0 text-support" />
    </>
  );
  if (!onClick) return <span className={classes}>{face}</span>;
  const button = (
    <button
      type="button"
      aria-label={label}
      onClick={onClick}
      className={cn(classes, "hover:bg-row-hover")}
    >
      {face}
    </button>
  );
  return tooltip === undefined ? (
    button
  ) : (
    <Tooltip>
      <TooltipTrigger asChild>{button}</TooltipTrigger>
      <TooltipContent className="wrap-anywhere">{tooltip}</TooltipContent>
    </Tooltip>
  );
}

/**
 * The button at the bar's right end that opens quick access with an empty
 * field. A toolbar control with one edge, a fill, as a field and a picker
 * have (`shapes-and-fills.md`).
 */
function GoTo({ folded }: { folded: boolean }) {
  const { quickAccess } = useWorkbench();
  const keys = useGoToKeys();
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-keyshortcuts={keys?.shortcut}
          onClick={() => {
            quickAccess.show("");
          }}
          className={cn(
            GO_TO_BUTTON,
            "bg-well outline-none hover:bg-well-hover hover:text-content focus-visible:shadow-[var(--focus-ring)]",
          )}
        >
          <GoToFace folded={folded} />
        </button>
      </TooltipTrigger>
      {folded && <TooltipContent>{GO_TO}</TooltipContent>}
    </Tooltip>
  );
}

/** The keys of quick access, as the keycap prints them and as `aria-keyshortcuts` says them. */
function useGoToKeys() {
  const { keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  return keybindings.keysOf("workbench.action.quickOpen");
}

function GoToFace({ folded }: { folded: boolean }) {
  const keys = useGoToKeys();
  return (
    <>
      {folded ? (
        <Search role="img" aria-label={GO_TO} className="size-3.5 shrink-0" />
      ) : (
        <Search aria-hidden className="size-3.5 shrink-0" />
      )}
      {!folded && <span>{GO_TO}</span>}
      {keys && (
        <Kbd aria-hidden className="rounded-[3px]">
          {keys.label}
        </Kbd>
      )}
    </>
  );
}
