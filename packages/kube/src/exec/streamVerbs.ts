import { useClusterVersion, type Discovery } from "../discovery";

export const STREAM_NEEDS_CREATE = "cluster.streamNeedsCreate";

export function useStreamNeedsCreate(
  discovery: Discovery,
  space: string | undefined,
): boolean {
  return useClusterVersion(discovery, space)?.streamNeedsCreate === true;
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
