import { LoaderCircle, TriangleAlert } from "lucide-react";
import type { Workbench } from "../services";
import { ShellEnvironmentFailure } from "./ShellEnvironmentFailure";
import { SHELL_ENVIRONMENT_TITLE } from "./shellEnvironmentIds";

/** While Twigo runs without the login shell's environment, why and a retry, and while that loads again, that it does (ARCHITECTURE 6.1). */
export function registerShellEnvironmentWaits({
  waits,
  shellEnvironment,
}: Workbench): void {
  waits.register({
    order: 200,
    changes: [shellEnvironment.changes],
    waits: () => {
      const { current, retrying } = shellEnvironment;
      if (retrying) {
        return [
          {
            id: "shell environment",
            text: "Loading shell environment…",
            icon: LoaderCircle,
            spin: true,
          },
        ];
      }
      if (current.state !== "failed") return [];
      return [
        {
          id: "shell environment",
          text: SHELL_ENVIRONMENT_TITLE,
          icon: TriangleAlert,
          content: <ShellEnvironmentFailure failed={current} />,
        },
      ];
    },
  });
}
