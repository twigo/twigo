import { useChanges, type EditorProps } from "@twigo/workbench";
import { SessionActions } from "../xterm/SessionActions";
import type { DebugTabs } from "./tabs";

/** The state of the active debug tab and its actions, at the right of its tab strip; a form has neither. */
export function DebugActions({ uri, tabs }: EditorProps & { tabs: DebugTabs }) {
  useChanges(tabs.changes);
  const tab = tabs.get(uri);
  return tab && !tab.asks ? (
    <SessionActions uri={uri} status={tab.getStatus()} ended="debug.ended" />
  ) : null;
}
