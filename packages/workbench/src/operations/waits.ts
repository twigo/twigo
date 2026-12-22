import { LoaderCircle } from "lucide-react";
import type { Workbench } from "../services";

/** The runs that wait, such as for a deleted object to go, each until it ends or the person stops waiting. */
export function registerOperationWaits({ waits, operations }: Workbench): void {
  waits.register({
    order: 600,
    changes: [operations.changes],
    waits: () =>
      operations.running.map(({ id, context, text, stop }) => ({
        id: `operation ${String(id)}`,
        text,
        icon: LoaderCircle,
        spin: true,
        tooltip: context === null ? text : `${context}: ${text}`,
        action: { label: "Stop waiting", run: stop, ends: true },
      })),
  });
}
