import { notify } from "@twigo/ui";
import type { Workbench } from "../services";
import { pageAddress, type Page } from "./address";

/** Opens `page` as a tab, or with no space to open it in says that `what` needs a cluster and offers `instead`. */
export function openPage(
  { editors, spaces }: Pick<Workbench, "editors" | "spaces">,
  page: Page,
  what: string,
  instead: { readonly label: string; readonly run: () => void },
): void {
  if (spaces.active !== undefined) {
    editors.open(pageAddress(page));
    return;
  }
  notify.warning(`${what} needs a cluster, since it opens as a tab.`, {
    key: `page.${page}`,
    action: instead,
  });
}
