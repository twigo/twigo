import type { Discovery } from "./discovery";
import { servedAs } from "./discovery";
import { parseListUri } from "./uri";

/**
 * The namespaces a list shows whatever the space's scope is, which its URI
 * names, where its kind has namespaces to narrow by; none for one that follows
 * the space's scope.
 */
export function listScope(
  discovery: Pick<Discovery, "last">,
  uri: URL,
): readonly string[] | undefined {
  const input = parseListUri(uri.href);
  const namespaces = input?.namespaces;
  if (!input || !namespaces || namespaces.length === 0) return undefined;
  const found = discovery.last(input.space);
  const served = servedAs(
    found?.state === "ready" ? found.value : [],
    input.gvr,
  );
  return served?.namespaced === true ? namespaces : undefined;
}
