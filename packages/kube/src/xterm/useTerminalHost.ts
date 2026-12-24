import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { useChanges, useEditorShown, useWorkbench } from "@twigo/workbench";
import type { ShellTerminal } from "./terminal";

/**
 * Puts a tab's terminal into the element the returned callback ref is given
 * while it shows, fits it to the element, and gives it the focus when the
 * panel is shown again with this tab active. The terminal takes the tab's
 * focus once it is on the page; a tab nothing started has no terminal, and
 * takes it in its `root`. `space` is the tab's, whose panel is the one that
 * shows again.
 */
export function useTerminalHost(
  tab: ShellTerminal | undefined,
  uri: string,
  space: string | undefined,
  root: HTMLElement | null,
): (element: HTMLDivElement | null) => void {
  const { spaces, editors, quickAccess } = useWorkbench();
  useChanges(spaces.changes);
  const [container, setContainer] = useState<HTMLDivElement | null>(null);
  const shown = useEditorShown();
  const panelVisible = space ? spaces.state(space).panel.visible : false;

  useLayoutEffect(() => {
    if (!tab || !container) return;
    tab.attach(container);
    const observer = new ResizeObserver(() => {
      tab.layout();
    });
    observer.observe(container);
    return () => {
      observer.disconnect();
    };
  }, [tab, container]);

  useEffect(() => {
    if (!tab || !container) return;
    tab.setShown(shown);
    return () => {
      tab.setShown(false);
    };
  }, [tab, container, shown]);

  const opened = tab?.opened === true;
  // Registered again as the terminal opens and as it comes onto the page, which serves a request that waited for it.
  useEffect(() => {
    if (!tab || !root) return;
    const restored = () => tab.getStatus().state === "restored";
    return editors.focus.register(uri, {
      get ready() {
        return restored() || (tab.opened && tab.host.isConnected);
      },
      focus: () => {
        if (restored()) root.focus();
        else tab.focus();
      },
    });
  }, [editors, uri, tab, root, opened, container]);

  const wasVisible = useRef(panelVisible);
  useEffect(() => {
    const shownNow = panelVisible && !wasVisible.current;
    wasVisible.current = panelVisible;
    if (
      shownNow &&
      shown &&
      editors.activeIn("panel") === uri &&
      quickAccess.session === undefined
    ) {
      editors.focus.request(uri);
    }
  }, [editors, panelVisible, quickAccess, shown, uri]);

  return setContainer;
}
