import { expect, test } from "vitest";
import { grantLine } from "./words";

test("the grant's sentence says what the agent reads, what it gets masked and what it reads as it is, as the core's plan does", () => {
  expect(grantLine("an agent", "kind-a", { only: ["a", "b"] }, false)).toBe(
    "an agent reads kind-a: the namespaces a and b, without logs; it never changes anything, though it may dry-run a change it proposes, which only you apply, and gets Secrets and Helm values masked but everything else as it is.",
  );
  expect(grantLine("Cursor", "prod-eu", "all", true)).toBe(
    "Cursor reads prod-eu: every namespace, with the pods' logs; it never changes anything, though it may dry-run a change it proposes, which only you apply, and gets Secrets and Helm values masked but everything else as it is.",
  );
});

test("the grant's scope names one namespace, lists several, and says when there is none", () => {
  const line = (namespaces: Parameters<typeof grantLine>[2]) =>
    grantLine("an agent", "kind-a", namespaces, false);
  expect(line({ only: ["a"] })).toContain("kind-a: the namespace a, without");
  expect(line({ only: ["a", "b", "c"] })).toContain(
    "kind-a: the namespaces a, b and c, without",
  );
  expect(line({ only: [] })).toContain("kind-a: no namespace, without");
});
