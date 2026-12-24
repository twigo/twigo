import { useChanges, type EditorProps } from "@twigo/workbench";
import { parseExecUri } from "../uri";
import { SessionActions } from "../xterm/SessionActions";
import type { ExecTabs } from "./tabs";

/** The state of the active shell tab and its actions, at the right of its tab strip. */
export function ExecActions({ uri, tabs }: EditorProps & { tabs: ExecTabs }) {
  useChanges(tabs.changes);
  const input = parseExecUri(uri);
  return (
    input && (
      <SessionActions
        uri={uri}
        status={tabs.tab(uri, input).getStatus()}
        ended="exec.ended"
      />
    )
  );
}
