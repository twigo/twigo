import { Blocks } from "lucide-react";
import { openPage, type Workbench } from "@twigo/workbench";
import type { ListServices } from "../services";
import { ExtensionsPage } from "./ExtensionsPage";

/** The Extensions page and the command that opens it. */
export function registerExtensions(
  workbench: Workbench,
  services: ListServices,
): void {
  workbench.editors.register({
    kind: "extensions",
    title: () => "Extensions",
    icon: ({ className }) => <Blocks className={className} />,
    component: ({ uri }) => <ExtensionsPage uri={uri} services={services} />,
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
