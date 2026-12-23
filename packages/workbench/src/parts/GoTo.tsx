import { useState } from "react";
import { Search } from "lucide-react";
import {
  ButtonTip,
  cn,
  IconButton,
  Kbd,
  STAGE_COPIES,
  Tooltip,
  TooltipContent,
  TooltipTrigger,
  useStage,
} from "@twigo/ui";
import { useChanges, useWorkbench } from "../react";
import { useHandOnFocus } from "./useHandOnFocus";

const GO_TO = "Go to";
const QUICK_OPEN = "workbench.action.quickOpen";
const FIELD =
  "flex h-6 items-center gap-2 rounded-md pr-1 pl-2 text-xs text-support";

/** Whether the field shows its key. */
const KEYS: readonly [boolean, boolean] = [true, false];

/**
 * Opens quick access with an empty field, from the side bar's top row
 * (ARCHITECTURE 4.5). A toolbar control with one edge, a fill, as a field and a
 * picker have (`shapes-and-fills.md`); a side bar too narrow for its key has it
 * in the tooltip.
 */
export function GoToField({ className }: { className?: string }) {
  const { quickAccess, keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const shortcut = keybindings.keysOf(QUICK_OPEN);
  const [field, setField] = useState<HTMLElement | null>(null);
  const [copies, setCopies] = useState<HTMLElement | null>(null);
  const { stage: keys } = useStage(KEYS, field, copies, shortcut?.label ?? "");
  const face = (withKeys: boolean) => (
    <>
      <Search aria-hidden className="size-3.5 shrink-0" />
      <span>{GO_TO}</span>
      {withKeys && shortcut && (
        <Kbd aria-hidden className="ml-auto rounded-[3px]">
          {shortcut.label}
        </Kbd>
      )}
    </>
  );
  return (
    <div className={cn("relative min-w-0", className)}>
      <Tooltip>
        <TooltipTrigger asChild>
          <button
            ref={setField}
            type="button"
            aria-keyshortcuts={shortcut?.shortcut}
            onClick={() => {
              quickAccess.show("");
            }}
            className={cn(
              FIELD,
              "w-full overflow-hidden bg-well whitespace-nowrap outline-none hover:bg-well-hover hover:text-content focus-visible:shadow-[var(--focus-ring)]",
            )}
          >
            {face(keys)}
          </button>
        </TooltipTrigger>
        {!keys && (
          <TooltipContent>
            <ButtonTip label={GO_TO} keys={shortcut?.label} />
          </TooltipContent>
        )}
      </Tooltip>
      <div aria-hidden ref={setCopies} className={STAGE_COPIES}>
        {KEYS.map((withKeys) => (
          <div key={String(withKeys)} className={cn(FIELD, "w-max")}>
            {face(withKeys)}
          </div>
        ))}
      </div>
    </div>
  );
}

/** The same as an icon, where the side bar that holds the field is hidden. */
export function GoToButton() {
  const { quickAccess, keybindings } = useWorkbench();
  useChanges(keybindings.changes);
  const keys = keybindings.keysOf(QUICK_OPEN)?.label;
  const ref = useHandOnFocus<HTMLButtonElement>();
  return (
    <IconButton
      ref={ref}
      icon={Search}
      label={GO_TO}
      {...(keys !== undefined && { keys })}
      onClick={() => {
        quickAccess.show("");
      }}
    />
  );
}
