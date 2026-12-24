import "@xterm/xterm/css/xterm.css";
import { useMemo, useState } from "react";
import { Bug, Hourglass, SquareTerminal } from "lucide-react";
import { CLUSTER_SESSIONS } from "@twigo/protocol";
import { Banner, Button, EmptyState } from "@twigo/ui";
import {
  useChanges,
  useScopeKeys,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { PODS } from "../kinds";
import { parseExecUri } from "../uri";
import { InternalStop } from "../InternalStop";
import { useTerminalHost } from "../xterm/useTerminalHost";
import { internalEnd } from "../xterm/words";
import type { ExecTabs } from "./tabs";
import { execTitle } from "./words";

/** The command that starts a tab's shell again; its button asks it of a tab that has ended or never started. */
export const RESTART_SHELL = "k8s.shell.restart";

/**
 * A shell tab in the panel (ARCHITECTURE 4.6): the terminal the service
 * keeps for its URI, moved into this view while it shows, and what the
 * session says that the terminal cannot: that it waits for a place, that it
 * ended, that nothing started it.
 */
export function ExecEditor({ uri, tabs }: EditorProps & { tabs: ExecTabs }) {
  const { keys, commands } = useWorkbench();
  useChanges(tabs.changes);
  const input = useMemo(() => parseExecUri(uri), [uri]);
  const tab = useMemo(
    () => (input ? tabs.tab(uri, input) : undefined),
    [input, tabs, uri],
  );
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const setContainer = useTerminalHost(tab, uri, input?.space, root);
  const status = tab?.getStatus();
  const ended = status?.state === "ended" || status?.state === "restored";

  useScopeKeys(root, { "exec.ended": ended });

  if (!input || !tab || !status) {
    return (
      <EmptyState title="Not a shell tab" className="h-full">
        {uri}
      </EmptyState>
    );
  }

  const restart = () => {
    const lookup = keys.overlay(keys.lookup(root), { "exec.ended": true });
    void commands.execute(RESTART_SHELL, lookup, { uri });
  };

  const debug = () => {
    const { space, namespace, pod, container } = input;
    void commands.execute("k8s.debug.open", keys.lookup(root), {
      space,
      gvr: PODS,
      namespace,
      name: pod,
      container,
    });
  };

  if (status.state === "restored") {
    return (
      <div
        ref={setRoot}
        tabIndex={-1}
        className="h-full bg-editor outline-none"
      >
        <EmptyState
          icon={SquareTerminal}
          title="This shell ended when Twigo closed"
          action={{ label: "Start", onClick: restart }}
          className="h-full"
        >
          <p>{execTitle(input)}</p>
          <p>A shell cannot be resumed; Start opens a new one.</p>
        </EmptyState>
      </div>
    );
  }

  const stopped = internalEnd(status);
  return (
    <div
      ref={setRoot}
      tabIndex={-1}
      className="flex h-full min-h-0 flex-col bg-editor outline-none"
    >
      {status.state === "queued" && (
        <Banner
          tone="warn"
          icon={Hourglass}
          title={`Waiting for a place among the cluster's ${String(CLUSTER_SESSIONS)} sessions.`}
        >
          Close a shell to free one.
        </Banner>
      )}
      {status.state === "ended" && status.end.reason === "noShell" && (
        <Banner
          tone="info"
          icon={Bug}
          title="This container has no shell."
          action={
            <Button type="button" size="sm" variant="outline" onClick={debug}>
              Debug…
            </Button>
          }
        >
          A debug container brings one, with tools, and can see its files.
        </Banner>
      )}
      {stopped && <InternalStop error={stopped} reopen={restart} />}
      <div ref={setContainer} className="min-h-0 flex-1 pt-1 pl-2" />
    </div>
  );
}
