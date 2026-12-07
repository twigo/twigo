import { testWorkbench } from "@twigo/workbench/fake";
import { expect, test } from "vitest";
import { forward } from "../test/forward";
import { createEdits, editLookup } from "./edit/services";
import { withForward } from "./forward/keys";
import { rolloutLookup } from "./rollout/keys";

const OBJECT_PROTOTYPE = ["constructor", "toString", "__proto__"];

test("the lookups of an editor's edit, of a rollback and of a forward answer their own keys only", async () => {
  const workbench = await testWorkbench();
  const edits = createEdits(workbench);
  const uri = "twigo://dev/object//apps/v1/deployments/default/web";
  const base = (key: string) => (key === "listFocus" ? true : undefined);
  for (const lookup of [
    editLookup(edits, uri, base),
    rolloutLookup(edits, uri, base),
    withForward(base, forward()),
  ]) {
    expect(lookup("listFocus")).toBe(true);
    for (const key of OBJECT_PROTOTYPE) expect(lookup(key)).toBeUndefined();
  }
});
