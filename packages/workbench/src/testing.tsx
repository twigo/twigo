import type { ComponentProps, ReactElement, ReactNode } from "react";
import { act, fireEvent } from "@testing-library/react";
import type { KeyboardLayout } from "@twigo/protocol";
import {
  ContextKeyRegistry,
  type ContextKeyDescriptor,
} from "./contextkey/registry";
import { ContextKeys } from "./contextkey/service";
import type { Area } from "./editors/registry";
import type { ErrorMessage } from "./ErrorMessage";
import { KeyboardMapper, pressId } from "./keybindings/mapper";
import { WorkbenchContext } from "./react";
import type { Workbench } from "./services";

export { checkKeptState, checkKeptValues } from "./state/kept";

export function inWorkbench(workbench: Workbench) {
  return ({ children }: { children: ReactNode }) => (
    <WorkbenchContext.Provider value={workbench}>
      {children}
    </WorkbenchContext.Provider>
  );
}

/** Context keys over a strict registry, which holds these keys and throws on any other. */
export function strictKeys(
  ...descriptors: readonly ContextKeyDescriptor[]
): ContextKeys {
  const keys = new ContextKeys(new ContextKeyRegistry(true));
  keys.registry.register(descriptors);
  return keys;
}

/** The title a test editor takes: the last segment of its address's path. */
export function nameOf(uri: URL): string {
  return uri.pathname.slice(uri.pathname.lastIndexOf("/") + 1);
}

/** The URIs of the editors whose tabs an area shows, by the panel id dockview gives each tab. */
export function tabsIn(area: Area): string[] {
  const panel = document.querySelector('[aria-label="Panel"]');
  return [
    ...document.querySelectorAll<HTMLElement>("[role=tab][data-tab-panel-id]"),
  ]
    .filter((tab) => (panel?.contains(tab) ?? false) === (area === "panel"))
    .map((tab) => tab.dataset.tabPanelId ?? "");
}

export function tabOf(uri: string): HTMLElement {
  const tab = [
    ...document.querySelectorAll<HTMLElement>("[role=tab][data-tab-panel-id]"),
  ].find((each) => each.dataset.tabPanelId === uri);
  if (!tab) throw new Error(`no tab for ${uri}`);
  return tab;
}

/** The empty part of the tab strip of an area's first group. */
export function stripOf(area: Area): HTMLElement {
  const panel = document.querySelector('[aria-label="Panel"]');
  const strip = [
    ...document.querySelectorAll<HTMLElement>(".dv-void-container"),
  ].find((each) => (panel?.contains(each) ?? false) === (area === "panel"));
  if (!strip) throw new Error(`no tab strip in the ${area} area`);
  return strip;
}

/**
 * A left click as a browser delivers it: the presses reach their listeners,
 * and then the nearest element that can take the focus takes it, or the
 * focus falls to the page, which jsdom does not do.
 */
export function click(element: Element): void {
  fireEvent.pointerDown(element, { button: 0 });
  fireEvent.mouseDown(element, { button: 0 });
  const focusable = element.closest<HTMLElement>(
    "button, input, textarea, [tabindex]",
  );
  if (focusable) focusable.focus();
  else if (document.activeElement instanceof HTMLElement) {
    document.activeElement.blur();
  }
  fireEvent.pointerUp(element, { button: 0 });
  fireEvent.mouseUp(element, { button: 0 });
  fireEvent.click(element, { button: 0 });
}

/**
 * Answers the plan the operations ask about as a press of its button does,
 * the name typed where it wants one. It waits for the plan, which comes from
 * the backend.
 */
export async function confirmAsking(workbench: Workbench): Promise<void> {
  let asking = workbench.operations.asking;
  for (let attempt = 0; asking === undefined; attempt++) {
    if (attempt === 200) throw new Error("no plan asks to be confirmed");
    await act(
      () =>
        new Promise<void>((resolve) => {
          setTimeout(resolve, 5);
        }),
    );
    asking = workbench.operations.asking;
  }
  const { plan, confirm } = asking;
  act(() => {
    confirm(plan.friction.kind === "typed" ? plan.friction.text : undefined);
  });
}

/** The words of a toast that `notifyError` raised: what leads its message, then the error's own. */
export function toastWords(message: unknown): string {
  const { lead = "", error } = (
    message as ReactElement<ComponentProps<typeof ErrorMessage>>
  ).props;
  return `${lead}${error.message}`;
}

/** Whether `scope` names the code, which an error does under its message. */
export function carriesCode(scope: HTMLElement, code: string): boolean {
  return scope.textContent.includes(code);
}

/** The command of each built-in rule with the id of its first press on a layout, which a test compares to find two commands on one key. */
export function firstPresses(
  workbench: Workbench,
  layout: KeyboardLayout,
): { command: string; press: string }[] {
  const mapper = new KeyboardMapper(layout, workbench.platform);
  return (["core", "builtin", "extension"] as const).flatMap((weight) =>
    workbench.keybindings.rules(weight).flatMap(({ command, chords }) => {
      const press = chords && mapper.press(chords[0]);
      return press ? [{ command, press: pressId(press) }] : [];
    }),
  );
}
