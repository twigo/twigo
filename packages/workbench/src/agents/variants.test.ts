import { expect, test } from "vitest";
import { agentVariants } from "./variants";

test("each choice takes its second variant from its word, and the first from none", () => {
  expect(agentVariants(null)).toEqual({ place: "page", notice: "status" });
  expect(agentVariants("")).toEqual({ place: "page", notice: "status" });
  expect(agentVariants("quick")).toEqual({ place: "quick", notice: "status" });
  expect(agentVariants("toast")).toEqual({ place: "page", notice: "toast" });
  expect(agentVariants("toast, quick")).toEqual({
    place: "quick",
    notice: "toast",
  });
  expect(agentVariants("page,status,unknown")).toEqual({
    place: "page",
    notice: "status",
  });
});
