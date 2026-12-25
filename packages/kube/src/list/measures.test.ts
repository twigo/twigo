import { expect, test } from "vitest";
import { readColumns } from "./measures";

test("a text filter leaves out a hidden Pods column that the server prints, and one the list draws goes by the columns it stands for", () => {
  const of = (group: string, resource: string) =>
    readColumns(
      { group, version: "v1", resource },
      { columns: { Pods: false }, widths: {} },
      new Set(),
      "3",
    );
  expect(of("example.com", "podsets")).toEqual({ Pods: false });
  expect(of("apps", "statefulsets")).toEqual({ Ready: false });
});
