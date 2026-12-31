import type { ComponentProps } from "react";
import type { Plan } from "@twigo/protocol";
import type { ConfirmDialogProps } from "@twigo/ui";
import { contextAccent, type ContextColors } from "../spaces/colors";
import { ContextBadge } from "./ContextBadge";

/** Where a dialog acts, in the context's colour, and a strip of it along the top where the context is production. */
export function contextProps(
  colors: ContextColors,
  on: ComponentProps<typeof ContextBadge>,
): Pick<ConfirmDialogProps, "badge" | "accent"> {
  return {
    badge: <ContextBadge {...on} />,
    ...(on.environment === "production" && {
      accent: contextAccent(colors.of(on.context)),
    }),
  };
}

/** What a plan has its dialog say, and the name it has typed. */
export function planProps({
  question,
  consequences,
  affected,
  commandLine,
  friction,
}: Plan): Pick<
  ConfirmDialogProps,
  "question" | "consequences" | "lists" | "command" | "typed"
> {
  return {
    question,
    consequences,
    lists: affected.map(({ title, objects }) => ({
      title,
      items: objects.map((object) => ({
        key: `${object.group}/${object.kind}/${object.namespace ?? ""}/${object.name}`,
        kind: object.kind,
        name: object.name,
        ...(object.namespace !== null && { detail: object.namespace }),
      })),
    })),
    ...(commandLine !== null && { command: commandLine }),
    ...(friction.kind === "typed" && { typed: friction.text }),
  };
}
