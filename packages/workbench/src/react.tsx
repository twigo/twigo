import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useEffect,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import type { Changes } from "./changes";
import type { ContextValue } from "./contextkey/when";
import type { Scope } from "./contextkey/service";
import type { Workbench } from "./services";

export const WorkbenchContext = createContext<Workbench | undefined>(undefined);

export function useWorkbench(): Workbench {
  const workbench = useContext(WorkbenchContext);
  if (!workbench) throw new Error("useWorkbench outside a WorkbenchContext");
  return workbench;
}

/**
 * Whether the editor that reads it is on screen: not behind another tab of
 * its group, and not under a maximized panel. A hidden editor keeps its
 * services and its place, but holds nothing the keyboard can reach.
 */
export const EditorShownContext = createContext(true);

export function useEditorShown(): boolean {
  return useContext(EditorShownContext);
}

/**
 * What takes the keyboard focus of the editor at `uri` while `enabled`
 * (ARCHITECTURE 4.3): the element the callback ref is given, which is also
 * returned once it is drawn. It is the root the editor's scope sits on.
 */
export function useFocusTarget(
  uri: string,
  enabled = true,
): readonly [HTMLElement | null, (element: HTMLElement | null) => void] {
  const { editors } = useWorkbench();
  const [element, setElement] = useState<HTMLElement | null>(null);
  useEffect(
    () =>
      enabled && element ? editors.focus.register(uri, element) : undefined,
    [editors, uri, enabled, element],
  );
  return [element, setElement];
}

/**
 * `values` on the context key scope of `element`, which is made once for the
 * element and written on each render: a value the scope holds already, as
 * `===` tells, emits nothing, so a list made in the render would emit at each,
 * and a key that `values` no longer has is unset (ARCHITECTURE 5.1).
 */
export function useScopeKeys(
  element: Element | null,
  values: Readonly<Record<string, ContextValue | undefined>>,
): void {
  const { keys } = useWorkbench();
  const scope = useRef<Scope>(undefined);
  const written = useRef<readonly string[]>([]);
  useLayoutEffect(() => {
    if (!element) return;
    const made = keys.scope(element);
    scope.current = made;
    return () => {
      scope.current = undefined;
      made.dispose();
    };
  }, [keys, element]);
  useLayoutEffect(() => {
    for (const key of written.current) {
      if (!(key in values)) scope.current?.set(key, undefined);
    }
    for (const [key, value] of Object.entries(values)) {
      scope.current?.set(key, value);
    }
    written.current = Object.keys(values);
  });
}

/**
 * How wide the actions at the right of a group's tab strip may be before a
 * tab gives way: what the strip leaves beside its tabs and its overflow
 * button. Undefined until the strip is measured.
 */
export const ActionRoomContext = createContext<number | undefined>(undefined);

export function useActionRoom(): number | undefined {
  return useContext(ActionRoomContext);
}

/** Re-renders whenever the registry or store behind `changes` changes. */
export function useChanges(changes: Changes): void {
  useSyncExternalStore(changes.subscribe, () => changes.version);
}

/**
 * The `onCloseAutoFocus` of a dialog that a command opens, which gives the
 * focus back to the element that held it when `open` turned true, or to the
 * active editor when that cannot take it. Radix returns it only to a trigger,
 * and such a dialog has none, so it fell to the page's body, where no key
 * does anything. A focus that went elsewhere meanwhile stays there.
 */
export function useReturnFocus(open: boolean): (event: Event) => void {
  const { editors } = useWorkbench();
  const opener = useRef<Element | null>(null);
  useLayoutEffect(() => {
    if (open) opener.current = document.activeElement;
  }, [open]);
  return useCallback(
    (event) => {
      event.preventDefault();
      if (document.activeElement === document.body) {
        editors.returnFocus(opener.current);
      }
    },
    [editors],
  );
}
