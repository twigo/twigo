import * as v from "valibot";
import { Changes } from "../changes";
import { appKey } from "../state/keys";
import type { StateStore } from "../state/store";

export const TOGGLE_SIDE_BAR = "workbench.action.toggleSidebarVisibility";

const SHOWN = appKey("parts/sidebar", {
  version: 1,
  schema: v.boolean(),
  fallback: true,
});

/** Whether the side bar shows: the app's, as its width is, since the clusters in it are not one space's. */
export class SideBar {
  readonly changes = new Changes();
  #shown: boolean;

  constructor(private readonly state: StateStore) {
    this.#shown = state.get(null, SHOWN);
  }

  get shown(): boolean {
    return this.#shown;
  }

  show(shown: boolean): void {
    if (shown === this.#shown) return;
    this.#shown = shown;
    this.state.set(null, SHOWN, shown);
    this.changes.emit();
  }
}
