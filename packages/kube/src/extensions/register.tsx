import { Blocks } from "lucide-react";
import { notify } from "@twigo/ui";
import { pageAddress, type Workbench } from "@twigo/workbench";
import type { ListServices } from "../services";
import { ExtensionsPage } from "./ExtensionsPage";

const OPEN_EXTENSIONS = "workbench.action.extensions";

/** The Extensions page and the command that opens it. */
export function registerExtensions(
  { editors, commands, spaces }: Workbench,
  services: ListServices,
): void {
  editors.register({
    kind: "extensions",
    title: () => "Extensions",
    icon: ({ className }) => <Blocks className={className} />,
    component: ({ uri }) => <ExtensionsPage uri={uri} services={services} />,
  });
  commands.register({
    id: OPEN_EXTENSIONS,
    title: "Extensions",
    category: "Preferences",
    icon: Blocks,
    run: () => {
      if (spaces.active !== undefined) {
        editors.open(pageAddress("extensions"));
        return;
      }
      notify.warning("Extensions needs a cluster, since it opens as a tab.", {
        key: OPEN_EXTENSIONS,
        action: {
          label: "Open Folder",
          run: () => {
            services.extensions.reveal(null);
          },
        },
      });
    },
  });
}
