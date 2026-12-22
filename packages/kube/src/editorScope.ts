import { scopeWords, type EditorScope } from "@twigo/workbench";
import { servedAs, type Discovery } from "./discovery";
import { parseListUri, parseObjectUri } from "./uri";

/**
 * A list whose URI names namespaces shows them whatever the space's scope is,
 * where its kind has namespaces to narrow by; one that follows the space's
 * scope says nothing of its own.
 */
export function listScope(
  discovery: Pick<Discovery, "last">,
  uri: URL,
): EditorScope | undefined {
  const input = parseListUri(uri.href);
  const namespaces = input?.namespaces;
  if (!input || !namespaces || namespaces.length === 0) return undefined;
  const found = discovery.last(input.space);
  const served = servedAs(
    found?.state === "ready" ? found.value : [],
    input.gvr,
  );
  if (served?.namespaced !== true) return undefined;
  return {
    namespaces,
    own: true,
    tooltip: `This list shows ${scopeWords(namespaces).all} whatever the cluster's scope is`,
  };
}

/** An object's page shows the namespace the object is in; a cluster-scoped object is in none. */
export function objectScope(uri: URL): EditorScope | undefined {
  const input = parseObjectUri(uri.href);
  if (input?.namespace === undefined) return undefined;
  return {
    namespaces: [input.namespace],
    own: false,
    tooltip: `${input.name} is in ${input.namespace}`,
  };
}
