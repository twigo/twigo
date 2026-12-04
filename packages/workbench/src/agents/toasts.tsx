import { Bot } from "lucide-react";
import { notify } from "@twigo/ui";
import { spaceMark } from "../parts/spaceMark";
import type { Workbench } from "../services";
import { askKey } from "./service";

export function presentAsks({ agents, spaces }: Workbench): void {
  const shown = new Map<string, () => void>();
  agents.changes.subscribe(() => {
    const now = new Set(agents.asks.map(askKey));
    for (const [key, dismiss] of shown) {
      if (now.has(key)) continue;
      dismiss();
      shown.delete(key);
    }
    for (const ask of agents.asks) {
      const key = askKey(ask);
      if (shown.has(key)) continue;
      const { dismiss } = notify.choice(
        {
          tile: spaceMark(spaces.ofContext(ask.context)),
          icon: Bot,
          message: `${ask.label} asks to read ${ask.context}`,
          choices: [
            {
              label: "Grant…",
              run: () => {
                agents.openSheet(ask.client, ask.context);
              },
            },
            {
              label: "Not now",
              run: () => {
                agents.dismiss(ask);
              },
            },
          ],
        },
        `agent-ask-${key}`,
      );
      shown.set(key, dismiss);
    }
  });
}
