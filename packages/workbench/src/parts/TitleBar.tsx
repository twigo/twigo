import { useState, type ReactNode } from "react";
import {
  ChevronDown,
  ChevronRight,
  PanelLeft,
  Pin,
  Search,
} from "lucide-react";
import {
  cn,
  CutInTheMiddle,
  IconButton,
  Kbd,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  useWidth,
} from "@twigo/ui";
import { NEVER } from "../changes";
import type { EditorScope } from "../editors/registry";
import { useChanges, useWorkbench } from "../react";
import { scopeWords } from "../spaces/scope";
import { ModeChip, ModeChipCopy } from "./ModeChip";
import { TOGGLE_SIDE_BAR } from "./sideBar";
import {
  NAME_FLOOR,
  NAME_SEPARATOR,
  TITLE_FLOOR,
  TITLE_SEPARATOR,
} from "./strip";
import {
  BAR_GAP,
  SHOW_BUTTON,
  titleBarStage,
  TRAFFIC_LIGHTS,
} from "./titleBarStage";
import { useHandOnFocus } from "./useHandOnFocus";

const SCOPE_FLOOR = 16;

const BREADCRUMB = "flex items-center gap-0.5";
/** The scope and the editor's title share what the name leaves them, and are cut before it. */
const SHARES = "max-w-max flex-1 basis-0";
const GO_TO = "Go to";
const GO_TO_BUTTON =
  "flex h-6 items-center gap-2 rounded-md pr-1 pl-2 text-xs text-support";

/**
 * Where you are (ARCHITECTURE 4.2): the space, its namespace scope and the
 * active editor as a breadcrumb, whose crumbs before the last open their
 * pickers and whose last is a fact, and at the right end Go to, which opens
 * quick access. The side bar says the space, its colour and its mode (6.4),
 * so the bar says them only while that is hidden, and then holds the button
 * that shows it, after room for the window's buttons on macOS; a space with
 * one coloured context tints the bar's left end, as JetBrains tints it with a
 * project's colour. Where the bar is too narrow Go to folds to its icon and
 * its key, and then the chip folds to its icon. What each takes is measured on
 * hidden copies at their natural size, so that a fold never changes what
 * decides it; the copies stay mounted without a space, and the breadcrumb
 * then takes nothing, whatever its copy last measured.
 */
export function TitleBar() {
  const { spaces, colors, sideBar, platform } = useWorkbench();
  useChanges(spaces.changes);
  useChanges(colors.changes);
  useChanges(sideBar.changes);
  const editor = useActiveEditor();
  const [bar, setBar] = useState<HTMLElement | null>(null);
  const [words, setWords] = useState<HTMLElement | null>(null);
  const [whole, setWhole] = useState<HTMLElement | null>(null);
  const [icon, setIcon] = useState<HTMLElement | null>(null);
  const space = spaces.active;
  const bare = sideBar.shown;
  const color = !bare && space ? colors.ofSpace(space) : undefined;
  const room = !bare && platform === "mac" ? TRAFFIC_LIGHTS : 0;
  const name = space?.contexts.join(" + ") ?? "";
  const namespaces = space ? spaces.state(space.id).namespaces : [];
  const width = useWidth(bar);
  const crumbs = useWidth(words);
  const { goToFolded, chipFolded } = titleBarStage(width, {
    lead: bare ? 0 : room + SHOW_BUTTON,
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
        style={{ paddingLeft: room }}
        className={cn(BREADCRUMB, "min-w-0 overflow-hidden")}
      >
        {!bare && <ShowSideBar />}
        {space && (
          <Breadcrumb
            name={name}
            namespaces={namespaces}
            editor={editor}
            bare={bare}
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
              editor={editor}
              bare={bare}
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

/**
 * What the active editor tells the breadcrumb: its title, without the
 * namespaces its tab adds when they are its own, and the namespaces it shows
 * where they are not the space's scope.
 */
function useActiveEditor():
  { title: string; scope: EditorScope | undefined } | undefined {
  const { editors } = useWorkbench();
  useChanges(editors.changes);
  const uri = editors.active;
  const provider = uri === undefined ? undefined : editors.resolve(uri);
  useChanges(provider?.scopeChanges ?? NEVER);
  if (uri === undefined || !provider) return undefined;
  const url = new URL(uri);
  return {
    title: editors.title(uri) ?? provider.title(url),
    scope: provider.scope?.(url),
  };
}

function ShowSideBar() {
  const { commands, keys } = useWorkbench();
  const ref = useHandOnFocus<HTMLButtonElement>();
  return (
    <IconButton
      ref={ref}
      icon={PanelLeft}
      label="Show the side bar"
      className="mr-1"
      onClick={() => {
        void commands.execute(TOGGLE_SIDE_BAR, keys.lookup(null));
      }}
    />
  );
}

function Breadcrumb({
  name,
  namespaces,
  editor,
  bare,
  chipFolded = false,
  copy = false,
}: {
  name: string;
  namespaces: readonly string[];
  editor: ReturnType<typeof useActiveEditor>;
  /** Without the space and its mode, which the side bar says. */
  bare: boolean;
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
      {!bare && (
        <>
          <Crumb
            label={`Switch cluster, ${name}`}
            onClick={opening("ctx ")}
            className="font-medium"
          >
            <CutInTheMiddle
              text={name}
              floor={NAME_FLOOR}
              separator={NAME_SEPARATOR}
            />
          </Crumb>
          {copy ? <ModeChipCopy /> : <ModeChip folded={chipFolded} />}
          <ChevronRight aria-hidden className="size-3.5 shrink-0 text-quiet" />
        </>
      )}
      {editor?.scope ? (
        <ScopeFact scope={editor.scope} copy={copy} />
      ) : (
        <Crumb
          label={`Select namespace, ${scope.shown}`}
          tooltip={scope.more > 0 ? scope.tooltip : undefined}
          onClick={opening("ns ")}
          className={cn(!copy && SHARES)}
        >
          <ScopeNames name={scope.name} more={scope.more} />
        </Crumb>
      )}
      {editor && (
        <>
          <ChevronRight aria-hidden className="size-3.5 shrink-0 text-quiet" />
          <span
            className={cn(
              "flex h-6 items-center px-1.5 text-body font-medium text-strong",
              !copy && SHARES,
            )}
          >
            <CutInTheMiddle
              text={editor.title}
              floor={TITLE_FLOOR}
              separator={TITLE_SEPARATOR}
            />
          </span>
        </>
      )}
    </>
  );
}

function ScopeNames({ name, more }: { name: string; more: number }) {
  return (
    <>
      <CutInTheMiddle text={name} floor={SCOPE_FLOOR} separator="-" />
      {more > 0 && (
        <span className="shrink-0 text-label text-support tabular-nums">
          +{more}
        </span>
      )}
    </>
  );
}

/**
 * The namespaces of what the active editor shows, as a fact: where they are
 * the editor's own, a pin marks them, and the tooltip says what they are.
 */
function ScopeFact({
  scope: { namespaces, tooltip, own },
  copy,
}: {
  scope: EditorScope;
  copy: boolean;
}) {
  const { name, more } = scopeWords(namespaces);
  const classes = cn(
    "flex h-6 items-center gap-1.5 rounded-md px-1.5 text-body",
    !copy && SHARES,
  );
  const face = (
    <>
      {own && <Pin aria-hidden className="size-3 shrink-0 text-quiet" />}
      <ScopeNames name={name} more={more} />
    </>
  );
  if (copy) return <span className={classes}>{face}</span>;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <span
          role="group"
          tabIndex={0}
          aria-label={tooltip}
          className={cn(
            classes,
            "outline-none focus-visible:shadow-[var(--focus-ring)]",
          )}
        >
          {face}
        </span>
      </TooltipTrigger>
      <TooltipContent className="wrap-anywhere">{tooltip}</TooltipContent>
    </Tooltip>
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
