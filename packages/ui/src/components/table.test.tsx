import { cleanup, render, screen, within } from "@testing-library/react";
import { afterEach, expect, test } from "vitest";
import { Table } from "./table";

afterEach(cleanup);

const COLUMNS = ["Name", "Port"];

test("a table without a template is a table, whose columns take what their cells need", () => {
  render(
    <Table
      label="Ports"
      columns={COLUMNS}
      rows={[["http", "80"]]}
      numeric={[false, true]}
    />,
  );
  const table = screen.getByRole("table", { name: "Ports" });
  expect(table.tagName).toBe("TABLE");
  expect(table.style.getPropertyValue("--columns")).toBe("");
  expect(table.hasAttribute("role")).toBe(false);
  expect(
    within(table)
      .getAllByRole("columnheader")
      .map((header) => header.textContent),
  ).toEqual(COLUMNS);
  expect(within(table).getByText("80").className).toContain("tabular-nums");
});

test("tables given one template carry it alike, and each element names its role", () => {
  const template = "minmax(96px, 1fr) 44px";
  render(
    <>
      <Table
        label="First"
        columns={COLUMNS}
        rows={[["http", "80"]]}
        template={template}
      />
      <Table
        label="Second"
        columns={COLUMNS}
        rows={[
          ["a-much-longer-name", "8080"],
          ["b", "1"],
        ]}
        template={template}
      />
    </>,
  );
  const [first, second] = screen.getAllByRole("table");
  expect(first?.style.getPropertyValue("--columns")).toBe(template);
  expect(second?.style.getPropertyValue("--columns")).toBe(template);
  for (const table of [first, second]) {
    if (!table) throw new Error("two tables");
    const inside = within(table);
    expect(table.getAttribute("role")).toBe("table");
    expect(inside.getAllByRole("rowgroup")).toHaveLength(2);
    for (const row of inside.getAllByRole("row")) {
      expect(row.getAttribute("role")).toBe("row");
      expect(row.children).toHaveLength(COLUMNS.length);
    }
    expect(inside.getAllByRole("columnheader")).toHaveLength(COLUMNS.length);
  }
});
