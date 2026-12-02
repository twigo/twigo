import { useSyncExternalStore } from "react";
import { useEditorShown } from "@twigo/workbench";

function subscribe(listener: () => void): () => void {
  document.addEventListener("visibilitychange", listener);
  return () => {
    document.removeEventListener("visibilitychange", listener);
  };
}

/**
 * Whether what the editor draws is drawn: the document is visible, as
 * `visibilitychange` says, and the editor is on screen, behind no other tab
 * and under no maximized panel. A hidden window or editor reads no metrics,
 * and the views that hold their acknowledgements while the editor is hidden
 * take this as their `shown`; the release page takes `useEditorShown()`
 * alone, since a hidden window runs no frame and acknowledges nothing.
 */
export function useVisible(): boolean {
  const shown = useEditorShown();
  const visible = useSyncExternalStore(subscribe, () => !document.hidden);
  return shown && visible;
}
