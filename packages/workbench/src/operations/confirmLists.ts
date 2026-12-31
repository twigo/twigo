import type { Plan } from "@twigo/protocol";
import type { ConfirmList } from "@twigo/ui";

/** The objects a plan's dialog lists, under what happens to them. */
export function confirmLists({ affected }: Plan): ConfirmList[] {
  return affected.map(({ title, objects }) => ({
    title,
    items: objects.map((object) => ({
      key: `${object.group}/${object.kind}/${object.namespace ?? ""}/${object.name}`,
      kind: object.kind,
      name: object.name,
      ...(object.namespace !== null && { detail: object.namespace }),
    })),
  }));
}
