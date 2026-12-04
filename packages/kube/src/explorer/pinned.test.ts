import { expect, test } from "vitest";
import { createFake } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/fake";
import { PinnedLists } from "./pinned";

test("a pinned list whose address does not parse, as an earlier build's did not, is not listed", async () => {
  const pin = (uri: string) => ({ uri, title: "Pods", detail: "" });
  const fake = createFake();
  fake.reply("state_load", {
    app: {},
    spaces: {
      "prod-eu": {
        "view/kube.pinned": JSON.stringify({
          version: 1,
          value: [
            pin("k8s-list://prod-eu/v1/pods"),
            pin("twigo://prod-eu/list/v1/pods?h=error"),
          ],
        }),
      },
    },
  });
  const workbench = await testWorkbench(fake);
  expect(new PinnedLists(workbench.spaces).list("prod-eu")).toEqual([
    pin("twigo://prod-eu/list/v1/pods?h=error"),
  ]);
});
