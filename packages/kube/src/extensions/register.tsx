import { Blocks } from "lucide-react";
import { openPage, type Workbench } from "@twigo/workbench";
import type { ListServices } from "../services";
import { registerExtensionActions } from "./actions";
import { ExtensionsPage } from "./ExtensionsPage";
import { ExtensionPages } from "./page";

/** The Extensions page and the command that opens it. */
export function registerExtensions(
  workbench: Workbench,
  services: ListServices,
): void {
  registerExtensionActions(workbench, services);
  const pages = new ExtensionPages(workbench);
  workbench.editors.onClose((uri) => {
    pages.close(uri);
  });
  services.discovery.onMoved(() => {
    pages.forgetPreviews();
  });
  workbench.editors.register({
    kind: "extensions",
    title: () => "Extensions",
    icon: ({ className }) => <Blocks className={className} />,
    component: ({ uri }) => (
      <ExtensionsPage uri={uri} services={services} pages={pages} />
    ),
  });
  workbench.commands.register({
    id: "workbench.action.extensions",
    title: "Extensions",
    category: "Preferences",
    icon: Blocks,
    run: () => {
      openPage(workbench, "extensions", "Extensions", {
        label: "Open Folder",
        run: () => {
          services.extensions.reveal(null);
        },
      });
    },
  });
}
