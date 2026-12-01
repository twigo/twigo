import { test } from "vitest";
import "../services";
import { checkKeptState } from "./kept";

test("every key the workbench declares has a stored value in the fixture that reads to its value and writes back to the same JSON", async () => {
  await checkKeptState();
});
