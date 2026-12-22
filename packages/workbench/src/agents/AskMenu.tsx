import { FullActionRow } from "@twigo/ui";
import { useWorkbench } from "../react";
import type { Ask } from "./service";
import { when } from "./words";

export function AskMenu({ asks }: { asks: readonly Ask[] }) {
  const workbench = useWorkbench();
  const lookup = workbench.keys.lookup(null);
  return (
    <ul aria-label="Asks" className="grid gap-2">
      {asks.map((ask) => (
        <li key={`${ask.client}\n${ask.context}`} className="grid gap-1">
          <p className="text-content">
            {ask.label} asks for {ask.context}
            <span className="text-quiet"> · {when(ask.at)}</span>
          </p>
          <div className="-ml-2">
            <FullActionRow
              label={`${ask.label} for ${ask.context}`}
              actions={workbench.actions("agents/ask", lookup, {
                client: ask.client,
                context: ask.context,
              })}
            />
          </div>
        </li>
      ))}
    </ul>
  );
}
