import { expect, test } from "vitest";
import { createMockBackend } from "@twigo/protocol/testing";
import { testWorkbench } from "@twigo/workbench/testing";
import { PinnedLists } from "./pinned";

test("a pinned list whose address does not parse, as an earlier build's did not, is not listed", async () => {
  const pin = (uri: string) => ({ uri, title: "Pods", detail: "" });
  const backend = createMockBackend("ready");
  await backend.invoke("state_set", [
    {
      space: "prod-eu",
      key: "view/kube.pinned",
      value: JSON.stringify({
        version: 1,
        value: [
          pin("k8s-list://prod-eu/v1/pods"),
          pin("twigo://prod-eu/list/v1/pods?h=error"),
        ],
      }),
    },
  ]);
  const workbench = await testWorkbench("ready", backend);
  expect(new PinnedLists(workbench.spaces).list("prod-eu")).toEqual([
    pin("twigo://prod-eu/list/v1/pods?h=error"),
  ]);
});
