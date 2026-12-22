import { Bot } from "lucide-react";
import type { Workbench } from "../services";
import { AskMenu } from "./AskMenu";
import { DraftMenu } from "./DraftMenu";
import {
  asksText,
  asksTooltip,
  draftsText,
  draftsTooltip,
  openedText,
} from "./words";

/** What agents ask and propose, and what one opened while the person worked. */
export function registerAgentWaits({
  waits,
  agents,
  agentOpens,
  editors,
}: Workbench): void {
  waits.register({
    order: 300,
    changes: [agents.changes],
    waits: () => {
      const { asks } = agents;
      return asks.length === 0
        ? []
        : [
            {
              id: "asks",
              text: asksText(asks),
              icon: Bot,
              tooltip: asksTooltip(asks),
              content: <AskMenu asks={asks} />,
            },
          ];
    },
  });
  waits.register({
    order: 400,
    changes: [agents.changes],
    waits: () => {
      const { drafts } = agents;
      return drafts.length === 0
        ? []
        : [
            {
              id: "drafts",
              text: draftsText(drafts),
              icon: Bot,
              tooltip: draftsTooltip(drafts),
              content: <DraftMenu drafts={drafts} />,
            },
          ];
    },
  });
  waits.register({
    order: 500,
    changes: [agentOpens.changes, editors.changes],
    waits: () => {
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
          tooltip: `Show ${provider.tooltip?.(url) ?? title}`,
          action: {
            label: "Show",
            run: () => {
              agentOpens.show();
            },
          },
        },
      ];
    },
  });
}
