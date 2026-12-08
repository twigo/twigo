import type { ClusterVersion } from "@twigo/protocol";
import { expect, test } from "vitest";
import { streamNeedsCreate } from "./streamVerbs";

const of = (gitVersion: string, emulated?: string): ClusterVersion => ({
  gitVersion,
  ...(emulated === undefined ? {} : { emulated }),
});

test.each([
  [of("v1.33.4"), false],
  [of("v1.34.2"), false],
  [of("v1.35.0"), true],
  [of("v1.37.3"), true],
  [of("v1.35.1+k3s1"), true],
  [of("v1.34.9-eks-1234"), false],
  [of("v2.0.0"), true],
  [of("1.37.0"), false],
  [of(""), false],
  [undefined, false],
  [of("v1.35.0", "v1.34"), false],
  [of("v1.37.0", "v1.35"), true],
  [of("v1.37.0", "v1.34"), false],
])("a server of %j asks create of a stream: %s", (version, asks) => {
  expect(streamNeedsCreate(version)).toBe(asks);
});
