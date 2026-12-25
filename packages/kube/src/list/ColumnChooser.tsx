import { Columns3 } from "lucide-react";
import { ActionDropdown } from "@twigo/ui";
import type { ColumnRule } from "../columns";

export function ColumnChooser<
  C extends { readonly name: string; readonly rule: ColumnRule },
>({
  offered,
  isShown,
  onShow,
}: {
  offered: readonly C[];
  isShown: (column: C) => boolean;
  onShow: (column: string, shown: boolean) => void;
}) {
  return (
    <ActionDropdown
      label="Choose columns"
      title="Columns"
      keepOpen
      actions={[
        offered.map((column) => ({
          id: column.name,
          label: column.rule.title ?? column.name,
          checked: isShown(column),
          run: () => {
            onShow(column.name, !isShown(column));
          },
        })),
      ]}
    >
      <button
        type="button"
        className="flex size-6 items-center justify-center rounded-md outline-none hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)] data-[state=open]:bg-row-hover"
      >
        <Columns3 aria-hidden className="size-3.5" />
      </button>
    </ActionDropdown>
  );
}
