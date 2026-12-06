import { Bot } from "lucide-react";
import { useChanges, useWorkbench } from "../react";
import type { StatusEntry } from "../views/registry";
import { AskMenu } from "./AskMenu";
import { DraftMenu } from "./DraftMenu";
import {
  asksText,
  asksTooltip,
  draftsText,
  draftsTooltip,
  openedText,
} from "./words";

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

export function useDraftEntries(): readonly StatusEntry[] {
  const { agents } = useWorkbench();
  useChanges(agents.changes);
  const { drafts, draftMenuOpen } = agents;
  if (drafts.length === 0) return [];
  return [
    {
      id: "drafts",
      text: draftsText(drafts),
      icon: Bot,
      quiet: true,
      tooltip: draftsTooltip(drafts),
      popover: {
        open: draftMenuOpen,
        onOpenChange: (open) => {
          agents.setDraftMenuOpen(open);
        },
        content: <DraftMenu drafts={drafts} />,
      },
    },
  ];
}

/** What an agent opened while the person worked; a click goes there. */
export function useOpenedEntries(): readonly StatusEntry[] {
  const { agentOpens, editors } = useWorkbench();
  useChanges(agentOpens.changes);
  useChanges(editors.changes);
  const { told } = agentOpens;
  const provider = told && editors.resolve(told.uri);
  if (!told || !provider) return [];
  const url = new URL(told.uri);
  const title = editors.title(told.uri) ?? provider.title(url);
  return [
    {
      id: "opened",
      text: openedText(told.label, title),
      icon: Bot,
      quiet: true,
      tooltip: `Show ${provider.tooltip?.(url) ?? title}`,
      run: () => {
        agentOpens.show();
      },
    },
  ];
}
