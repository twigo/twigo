import type { CSSProperties, ReactNode } from "react";
import { cn } from "../lib/cn";

/**
 * A few rows under named columns, read rather than worked through: a
 * pod's volumes, a Service's ports. Lists of objects are `DataGrid`s.
 * Cells keep to one line and the table scrolls sideways, but the last
 * column wraps, as it holds the longest text. `numeric` says, by column
 * index, which columns hold figures, which line up in tabular numerals.
 * Given a `template`, the table is a grid whose columns are the template's,
 * so tables that share one line up whatever their cells hold, and a cell
 * that may wrap says so itself. Its elements are no longer laid out as a
 * table, so each names its role.
 */
export function Table({
  label,
  columns,
  rows,
  numeric = [],
  template,
  className,
}: {
  label: string;
  columns: readonly string[];
  rows: readonly (readonly ReactNode[])[];
  numeric?: readonly boolean[];
  /** A `grid-template-columns` value that gives each column but the last the 12 px its cell leaves on its right. */
  template?: string;
  className?: string;
}) {
  const shared = template !== undefined;
  const role = (name: string) => (shared ? { role: name } : undefined);
  return (
    <div className={cn("overflow-x-auto", className)}>
      <table
        aria-label={label}
        {...role("table")}
        {...(shared && {
          style: { "--columns": template } as CSSProperties,
        })}
        className={cn(
          "w-full border-collapse text-left",
          shared && "grid grid-cols-[var(--columns)] items-baseline",
        )}
      >
        <thead {...role("rowgroup")} className={cn(shared && "contents")}>
          <tr
            {...role("row")}
            className={cn("text-xs text-support", shared && "contents")}
          >
            {columns.map((column) => (
              <th
                key={column}
                scope="col"
                {...role("columnheader")}
                className={cn(
                  "h-6 pr-3 font-semibold whitespace-nowrap last:pr-0",
                  shared && "flex items-center",
                )}
              >
                {column}
              </th>
            ))}
          </tr>
        </thead>
        <tbody {...role("rowgroup")} className={cn(shared && "contents")}>
          {rows.map((row, index) => (
            <tr
              key={index}
              {...role("row")}
              className={cn(
                shared
                  ? "contents"
                  : "border-t border-border-subtle align-baseline",
              )}
            >
              {row.map((cell, at) => (
                <td
                  key={at}
                  {...role("cell")}
                  className={cn(
                    "py-1 pr-3 whitespace-nowrap last:pr-0",
                    shared
                      ? "min-w-0 border-t border-border-subtle"
                      : "last:min-w-28 last:break-words last:whitespace-normal",
                    numeric[at] && "tabular-nums",
                  )}
                >
                  {cell}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </div>
  );
}
