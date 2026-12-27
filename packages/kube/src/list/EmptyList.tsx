import { isHelmList, type Parts, type Resource } from "@twigo/protocol";
import { EmptyState } from "@twigo/ui";
import { useWorkbench } from "@twigo/workbench";
import { inWords, kindIcon } from "../kinds";
import { leavesOut } from "./listStatus";
import { mayListWords, whereWords } from "./scope";

export function EmptyList({
  resource,
  space,
  scope,
  parts,
  filtered,
  onClear,
}: {
  resource: Resource;
  space: string;
  scope: readonly string[];
  parts: Parts;
  filtered: boolean;
  onClear: () => void;
}) {
  const { spaces } = useWorkbench();
  const { gvr } = resource;
  const Icon = kindIcon(gvr);
  const things = inWords(resource);
  const narrowed = scope.length > 0;
  const where = leavesOut(parts)
    ? "the namespaces shown"
    : (mayListWords(parts) ?? whereWords(spaces, space, scope));
  return filtered ? (
    <EmptyState
      icon={Icon}
      title={`No matching ${things} in ${where}`}
      action={{
        label: "Clear filters",
        onClick: onClear,
      }}
      className="py-16"
    >
      <p>No {things} match the filters.</p>
    </EmptyState>
  ) : (
    <EmptyState
      icon={Icon}
      title={`No ${things} in ${where}`}
      className="py-16"
    >
      <p>
        {leavesOut(parts)
          ? "The namespaces that are not ready are left out; the note beside the filter says which."
          : parts.omitted > 0
            ? `Nothing of this kind exists in them, and these credentials may not list ${isHelmList(gvr) ? "Secrets" : things} in the other ${String(parts.omitted)}.`
            : narrowed
              ? "Nothing of this kind exists in these namespaces."
              : "Nothing of this kind exists in the cluster."}
      </p>
    </EmptyState>
  );
}
