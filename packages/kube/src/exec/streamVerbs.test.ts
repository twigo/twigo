import { expect, test } from "vitest";
import { streamNeedsCreate } from "./streamVerbs";

test.each([
  ["v1.33.4", false],
  ["v1.34.2", false],
  ["v1.35.0", true],
  ["v1.37.3", true],
  ["v1.35.1+k3s1", true],
  ["v1.34.9-eks-1234", false],
  ["v2.0.0", true],
  ["1.37.0", false],
  ["", false],
  [undefined, false],
])("a server of %s asks create of a stream: %s", (version, asks) => {
  expect(streamNeedsCreate(version)).toBe(asks);
});
