import { expect, test } from "vitest";
import { grantLine } from "./words";

test("the grant's sentence says what the agent reads, what it gets masked and what it reads as it is, as the core's plan does", () => {
  expect(grantLine("an agent", "kind-a", { only: ["a", "b"] }, false)).toBe(
    "an agent reads kind-a: the namespaces a and b, without logs; it never changes anything, and gets Secrets and Helm values masked but everything else as it is.",
  );
  expect(grantLine("Cursor", "prod-eu", "all", true)).toBe(
    "Cursor reads prod-eu: every namespace, with the pods' logs; it never changes anything, and gets Secrets and Helm values masked but everything else as it is.",
  );
});
