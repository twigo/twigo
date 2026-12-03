import { expect, test } from "vitest";
import type { Column } from "../generated";
import { listQuery } from "../list";
import { compileQuery, runQuery, type QueryRow } from "./query";

test("only the choices' own keys count, not Object.prototype's", () => {
  const columns: Column[] = [
    { name: "Name", kind: "string", priority: 0 },
    { name: "constructor", kind: "string", priority: 1 },
  ];
  const query = listQuery({
    space: "kind-test",
    gvr: { group: "", version: "v1", resource: "widgets" },
    namespaced: false,
    text: "x",
    columns: {},
  });
  const rows: QueryRow[] = [
    {
      id: "w",
      namespace: null,
      created: null,
      received: 0,
      labels: {},
      controller: null,
      cells: ["w", "x"],
    },
  ];
  expect(runQuery(rows, compileQuery(query, columns)).rows).toEqual([]);
});
