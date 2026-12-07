import { expect, test } from "vitest";
import { PODS } from "../kinds";
import { objectTabs, viewOf } from "./tabs";

const DEPLOYMENTS = { group: "apps", version: "v1", resource: "deployments" };

test("a view that an object's kind lacks shows its Overview, and one it has is kept", () => {
  expect(viewOf("history", PODS)).toBe("overview");
  expect(viewOf("history", DEPLOYMENTS)).toBe("history");
  expect(viewOf("events", PODS)).toBe("events");
  expect(objectTabs(PODS).map(({ id }) => id)).not.toContain("history");
});
