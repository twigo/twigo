import { PanelBottom, Search } from "lucide-react";
import {
  ButtonTip,
  cn,
  Kbd,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { BAR_BUTTON, BAR_BUTTON_LIVE } from "./barButton";
import { isFolded, type Folds } from "./titleBarStage";
import { WaitsButton } from "./WaitsButton";

const GO_TO = "Go to";
const GO_TO_BUTTON =
  "flex h-6 items-center gap-2 rounded-md pr-1 pl-2 text-xs text-support";
const TOGGLE_PANEL = "workbench.action.togglePanel";

/**
 * The title bar's right end (ARCHITECTURE 4.2): what is there only while it
 * has something to say, a chord that waits for its next key, the sessions of a
 * hidden panel and what waits for the person, and then Go to, with as many of
 * them folded to their icons as `folds` says. As a `copy` it is only the look
 * of them, for the bar to measure.
 */
export function TitleBarEnd({
  folds,
  copy = false,
}: {
  folds: Folds;
  copy?: boolean;
}) {
  return (
    <div className="flex items-center gap-1">
      <ChordHint />
      <Sessions folded={isFolded("sessions", folds)} copy={copy} />
      <WaitsButton folded={isFolded("waits", folds)} copy={copy} />
      <GoTo folded={isFolded("goTo", folds)} copy={copy} />
    </div>
  );
}

/** The keys pressed of a chord, while it waits for the next. */
function ChordHint() {
  const { keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const { pending } = keybindings;
  if (pending.length === 0) return null;
  return (
    <span role="status" className={cn(BAR_BUTTON, "text-support")}>
      <Kbd>{keybindings.label(pending)}</Kbd> then the next key…
    </span>
  );
}

/** How many sessions run on in the hidden panel, which a click shows. */
function Sessions({ folded, copy }: { folded: boolean; copy: boolean }) {
  const { editors, spaces, commands, keys, keybindings } = useWorkbench();
  useChanges(editors.changes);
  useChanges(editors.sessionChanges);
  useChanges(spaces.changes);
  useChanges(keybindings.changes);
  const space = spaces.active;
  const count =
    space && !spaces.state(space.id).panel.visible
      ? editors.sessionsIn(space.id)
      : 0;
  if (count === 0) return null;
  const words = count === 1 ? "session" : "sessions";
  const face = (
    <>
      <PanelBottom aria-hidden className="size-3.5 shrink-0" />
      <span>
        <span className="tabular-nums">{count}</span>{" "}
        <span className={cn(folded && "sr-only")}>{words}</span>
      </span>
    </>
  );
  const className = cn(BAR_BUTTON, "text-support");
  if (copy) return <span className={className}>{face}</span>;
  const shortcut = keybindings.keysOf(TOGGLE_PANEL);
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-keyshortcuts={shortcut?.shortcut}
          onClick={() => {
            // The button goes as the panel shows, and the session takes the focus it held.
            void commands.execute(TOGGLE_PANEL, keys.lookup(null)).then(() => {
              editors.keepFocus("panel");
            });
          }}
          className={cn(className, BAR_BUTTON_LIVE, "hover:text-content")}
        >
          {face}
        </button>
      </TooltipTrigger>
      <TooltipContent>
        <ButtonTip label="Show the panel" keys={shortcut?.label} />
      </TooltipContent>
    </Tooltip>
  );
}

/**
 * The button that opens quick access with an empty field. A toolbar control
 * with one edge, a fill, as a field and a picker have (`shapes-and-fills.md`).
 */
function GoTo({ folded, copy }: { folded: boolean; copy: boolean }) {
  const { quickAccess, keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const shortcut = keybindings.keysOf("workbench.action.quickOpen");
  const face = (
    <>
      {folded ? (
        <Search role="img" aria-label={GO_TO} className="size-3.5 shrink-0" />
      ) : (
        <Search aria-hidden className="size-3.5 shrink-0" />
      )}
      {!folded && <span>{GO_TO}</span>}
      {shortcut && (
        <Kbd aria-hidden className="rounded-[3px]">
          {shortcut.label}
        </Kbd>
      )}
    </>
  );
  if (copy) return <span className={GO_TO_BUTTON}>{face}</span>;
  return (
    <Tooltip>
      <TooltipTrigger asChild>
        <button
          type="button"
          aria-keyshortcuts={shortcut?.shortcut}
          onClick={() => {
            quickAccess.show("");
          }}
          className={cn(
            GO_TO_BUTTON,
            "bg-well outline-none hover:bg-well-hover hover:text-content focus-visible:shadow-[var(--focus-ring)]",
          )}
        >
          {face}
        </button>
      </TooltipTrigger>
      {folded && <TooltipContent>{GO_TO}</TooltipContent>}
    </Tooltip>
  );
}
