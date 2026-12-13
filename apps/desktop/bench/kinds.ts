import type { Gvr } from "@twigo/protocol";

export const PODS: Gvr = { group: "", version: "v1", resource: "pods" };
export const DEPLOYMENTS: Gvr = {
  group: "apps",
  version: "v1",
  resource: "deployments",
};
