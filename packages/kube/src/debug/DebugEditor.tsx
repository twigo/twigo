import "@xterm/xterm/css/xterm.css";
import { useEffect, useMemo, useRef, useState } from "react";
import { CircleAlert, Hourglass, Loader } from "lucide-react";
import { CLUSTER_SESSIONS, type ShellEvent } from "@twigo/protocol";
import { Banner, Button, EmptyState } from "@twigo/ui";
import {
  ErrorMessage,
  useChanges,
  useScopeKeys,
  useWorkbench,
  type EditorProps,
} from "@twigo/workbench";
import { InternalStop } from "../InternalStop";
import { parseDebugUri } from "../uri";
import { useTerminalHost } from "../xterm/useTerminalHost";
import { internalEnd } from "../xterm/words";
import { DebugForm } from "./DebugForm";
import type { DebugTab, DebugTabs } from "./tabs";
import { startingWords } from "./words";

export const START_DEBUG = "k8s.debug.start";

/**
 * A debug tab in the panel (ARCHITECTURE 4.6): its form while nothing runs,
 * and then the terminal the service keeps for its URI, under a line that
 * says what the container waits for.
 */
export function DebugEditor({ uri, tabs }: EditorProps & { tabs: DebugTabs }) {
  const { keys, commands, editors } = useWorkbench();
  useChanges(tabs.changes);
  const input = useMemo(() => parseDebugUri(uri), [uri]);
  const tab = useMemo(
    () => (input ? tabs.tab(uri, input) : undefined),
    [input, tabs, uri],
  );
  const [root, setRoot] = useState<HTMLDivElement | null>(null);
  const [field, setField] = useState<HTMLInputElement | null>(null);
  const status = tab?.getStatus();
  const asks = tab?.asks === true;
  const refused = tab?.found?.state === "failed" ? tab.found.error : undefined;
  const setContainer = useTerminalHost(
    tab,
    uri,
    input?.space,
    asks && !refused ? field : root,
  );

  useScopeKeys(root, { "debug.ended": asks || status?.state === "ended" });

  useEffect(() => {
    if (asks) void tab.read();
  }, [tab, asks]);

  const face = asks ? (refused ? "refused" : "form") : "terminal";
  const shown = useRef(face);
  useEffect(() => {
    if (shown.current === face) return;
    shown.current = face;
    // The form, the terminal and a pod's refusal take each other's place: the focus that went with the one goes to the next.
    if (
      document.activeElement === document.body &&
      editors.activeIn("panel") === uri
    ) {
      editors.focus.request(uri);
    }
  }, [face, editors, uri]);

  if (!input || !tab || !status) {
    return (
      <EmptyState title="Not a debug tab" className="h-full">
        {uri}
      </EmptyState>
    );
  }

  const start = () => {
    const lookup = keys.overlay(keys.lookup(root), { "debug.ended": true });
    void commands.execute(START_DEBUG, lookup, { uri });
  };

  if (asks) {
    return (
      <div
        ref={setRoot}
        tabIndex={-1}
        className="flex h-full flex-col overflow-auto bg-editor outline-none"
      >
        {refused ? (
          <EmptyState
            icon={CircleAlert}
            title="No debug container can be added"
            action={{
              label: "Retry",
              onClick: () => {
                void tab.read();
              },
            }}
            className="flex-1 py-4"
          >
            <p className="max-w-md">
              <ErrorMessage
                error={refused}
                message={refused.message}
                className="justify-center"
              />
            </p>
          </EmptyState>
        ) : (
          <DebugForm tab={tab} field={setField} onStart={start} />
        )}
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
      <Waiting status={status} tab={tab} />
      {stopped && <InternalStop error={stopped} reopen={start} />}
      <div ref={setContainer} className="min-h-0 flex-1 pt-1 pl-2" />
    </div>
  );
}

/** What the tab waits for before its shell opens, with the way back to the form. */
function Waiting({
  status,
  tab,
}: {
  status: ShellEvent | { readonly state: "restored" };
  tab: DebugTab;
}) {
  const change = (
    <Button
      type="button"
      size="sm"
      variant="ghost"
      onClick={() => {
        tab.stop();
      }}
    >
      Change…
    </Button>
  );
  if (status.state === "queued") {
    return (
      <Banner
        tone="warn"
        icon={Hourglass}
        title={`Waiting for a place among the cluster's ${String(CLUSTER_SESSIONS)} sessions.`}
        action={change}
      >
        Close a shell to free one.
      </Banner>
    );
  }
  if (status.state !== "starting") return null;
  const { title, detail, stuck } = startingWords(status, tab.choice.image);
  return (
    <Banner
      tone={stuck ? "warn" : "info"}
      icon={stuck ? CircleAlert : Loader}
      title={title}
      {...(detail !== undefined && { detail })}
      action={change}
    >
      {stuck ? "The cluster goes on trying." : undefined}
    </Banner>
  );
}
