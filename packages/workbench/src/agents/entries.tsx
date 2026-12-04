import { Bot } from "lucide-react";
import { useChanges, useWorkbench } from "../react";
import type { StatusEntry } from "../views/registry";
import { AskMenu } from "./AskMenu";
import { askLine, asksText } from "./words";

export function useAskEntries(): readonly StatusEntry[] {
  const workbench = useWorkbench();
  const { agents } = workbench;
  useChanges(agents.changes);
  const { asks, menuOpen } = agents;
  const [newest] = asks;
  if (newest === undefined) return [];
  const text = asksText(asks);
  const base = { id: "asks", text, icon: Bot, quiet: true };
  if (asks.length === 1) {
    return [
      {
        ...base,
        tooltip: askLine(newest),
        run: () => {
          agents.openSheet(newest.client, newest.context);
        },
      },
    ];
  }
  return [
    {
      ...base,
      tooltip: `${text}: ${asks.map(askLine).join("; ")}`,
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
