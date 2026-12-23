import { PanelBottom } from "lucide-react";
import {
  ButtonTip,
  cn,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { Held } from "./Held";
import { FOOT_ROW, ROW_BUTTON } from "./rowButton";
import { useHiddenSessions } from "./useHiddenSessions";

const TOGGLE_PANEL = "workbench.action.togglePanel";

/**
 * The sessions that run on in the hidden panel, which a click shows
 * (ARCHITECTURE 4.1): a row of the side bar's foot, or in the window's top row
 * their number alone. As a `copy` it is only the look of it, to be measured.
 */
export function SessionsButton({
  inFoot = false,
  copy = false,
}: {
  inFoot?: boolean;
  copy?: boolean;
}) {
  const { editors, commands, keys, keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const count = useHiddenSessions();
  if (count === 0) return null;
  const words = count === 1 ? "session" : "sessions";
  const face = (
    <>
      <PanelBottom
        aria-hidden
        className={cn("shrink-0", inFoot ? "size-4" : "size-3.5")}
      />
      <span>
        <span className="tabular-nums">{count}</span>{" "}
        <span className={cn(!inFoot && "sr-only")}>{words}</span>
      </span>
    </>
  );
  const { box, live } = inFoot ? FOOT_ROW : ROW_BUTTON;
  const className = cn(box, "text-support");
  if (copy) return <span className={className}>{face}</span>;
  const shortcut = keybindings.keysOf(TOGGLE_PANEL);
  return (
    <Held>
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            type="button"
            aria-keyshortcuts={shortcut?.shortcut}
            onClick={({ currentTarget }) => {
              // The button goes as the panel shows, and the session takes the focus it held, not the editor.
              currentTarget.blur();
              void commands
                .execute(TOGGLE_PANEL, keys.lookup(null))
                .then(() => {
                  editors.keepFocus("panel");
                });
            }}
            className={cn(className, live, "hover:text-content")}
          >
            {face}
          </button>
        </TooltipTrigger>
        <TooltipContent side={inFoot ? "top" : "bottom"}>
          <ButtonTip
            label={
              inFoot
                ? "Show the panel"
                : `Show the panel, ${String(count)} ${words}`
            }
            keys={shortcut?.label}
          />
        </TooltipContent>
      </Tooltip>
    </Held>
  );
}
