import type { Draft } from "@twigo/protocol";
import { FullActionRow } from "@twigo/ui";
import { useWorkbench } from "../react";
import { draftLine, draftWhere, when } from "./words";

export function DraftMenu({ drafts }: { drafts: readonly Draft[] }) {
  const workbench = useWorkbench();
  const lookup = workbench.keys.lookup(null);
  return (
    <ul aria-label="Proposed changes" className="grid gap-2">
      {drafts.map((draft) => (
        <li key={draft.id} className="grid gap-1">
          <p className="text-content">
            {draftLine(draft)}
            <span className="text-quiet">
              {" "}
              · {draftWhere(draft)} · {when(draft.at)}
            </span>
          </p>
          <div className="-ml-2">
            <FullActionRow
              label={draftLine(draft)}
              actions={workbench.actions("agents/draft", lookup, {
                id: draft.id,
              })}
            />
          </div>
        </li>
      ))}
    </ul>
  );
}
