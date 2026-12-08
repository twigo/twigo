import type { ClusterVersion } from "@twigo/protocol";
import { useChanges, useWorkbench } from "@twigo/workbench";
import { useClusterVersion, type Discovery } from "../discovery";

export const STREAM_NEEDS_CREATE = "cluster.streamNeedsCreate";

/**
 * Whether kube-apiserver of this release authorizes the WebSocket upgrade of
 * an exec, an attach and a port-forward as `create` too, which it does from
 * 1.35 (ARCHITECTURE 6.3), by the release whose features it runs, the
 * emulated one where it emulates; a release that is not known, or not read,
 * asks for `get` only, and the refusal that may come says the rest.
 */
export function streamNeedsCreate(
  version: ClusterVersion | undefined,
): boolean {
  const match = /^v(\d+)\.(\d+)/.exec(
    version?.emulated ?? version?.gitVersion ?? "",
  );
  if (!match) return false;
  const major = Number(match[1]);
  const minor = Number(match[2]);
  return major > 1 || (major === 1 && minor >= 35);
}

export function useStreamNeedsCreate(
  discovery: Discovery,
  space: string | undefined,
): boolean {
  const { spaces } = useWorkbench();
  useChanges(spaces.changes);
  const context = spaces.list.find(({ id }) => id === space)?.contexts[0];
  return streamNeedsCreate(useClusterVersion(discovery, context));
}

export function streamRequires(
  key: (verb: string) => string,
  subresource: string,
  noun: string,
) {
  return [
    {
      when: key("get"),
      reason: `You may not get pods/${subresource}; Twigo needs get, kubectl's SPDY only create`,
    },
    {
      when: `!${STREAM_NEEDS_CREATE} || ${key("create")}`,
      reason: `From Kubernetes 1.35 ${noun} also needs create on pods/${subresource}`,
    },
  ];
}
