import { Bot } from "lucide-react";
import { useChanges, useWorkbench } from "../react";
import type { StatusEntry } from "../views/registry";
import { AskMenu } from "./AskMenu";
import { asksText, asksTooltip } from "./words";

export function useAskEntries(): readonly StatusEntry[] {
  const { agents } = useWorkbench();
  useChanges(agents.changes);
  const { asks, menuOpen } = agents;
  if (asks.length === 0) return [];
  return [
    {
      id: "asks",
      text: asksText(asks),
      icon: Bot,
      quiet: true,
      tooltip: asksTooltip(asks),
      popover: {
        open: menuOpen,
        onOpenChange: (open) => {
          agents.setMenuOpen(open);
        },
        content: <AskMenu asks={asks} />,
      },
    },
  ];
}
