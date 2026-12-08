import { testWorkbench } from "@twigo/workbench/fake";
import { expect, test } from "vitest";
import { forward } from "../test/forward";
import { createEdits, EDIT_KEYS, editLookup } from "./edit/services";
import { FORWARD_KEYS, withForward } from "./forward/keys";
import { ROLLOUT_KEYS, rolloutLookup } from "./rollout/keys";

const OBJECT_PROTOTYPE = ["constructor", "toString", "__proto__"];

test("the lookups of an editor's edit, of a rollback and of a forward answer their own keys only", async () => {
  const workbench = await testWorkbench();
  const { keys } = workbench;
  keys.registry.register([...EDIT_KEYS, ...ROLLOUT_KEYS, ...FORWARD_KEYS]);
  const edits = createEdits(workbench);
  const uri = "twigo://dev/object//apps/v1/deployments/default/web";
  for (const lookup of [
    editLookup(keys, edits, uri),
    rolloutLookup(keys, edits, uri),
    withForward(keys, forward()),
  ]) {
    for (const key of OBJECT_PROTOTYPE)
      expect(() => lookup(key)).toThrow("not registered");
  }
});
