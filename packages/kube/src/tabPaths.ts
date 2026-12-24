import { isHelmList, type Forward, type Gvr } from "@twigo/protocol";
import { scopeWords, type Workbench } from "@twigo/workbench";
import type { Discovery } from "./discovery";
import type { DraftEdits } from "./edit/drafts";
import { portWords } from "./forward/words";
import { PODS } from "./kinds";
import {
  parseDebugUri,
  parseDiffUri,
  parseDraftUri,
  parseHelmUri,
  parseExecUri,
  parseListUri,
  parseLogsUri,
  parseObjectUri,
  parseTerminalUri,
  parseManifestUri,
  type ObjectInput,
} from "./uri";

const SEPARATOR = " › ";

export type TabPaths = ReturnType<typeof tabPaths>;

/**
 * What a tab's tooltip says, in one order whatever the tab: the space's
 * context, the namespace, the kind, the object. The context is the one of
 * the tab's own space, which the URI names, whichever space is shown.
 */
export function tabPaths(
  { spaces, editors }: Pick<Workbench, "spaces" | "editors">,
  discovery: Pick<Discovery, "last">,
  drafts: Pick<DraftEdits, "proposal">,
) {
  const contextsOf = (space: string) =>
    spaces.list.find((each) => each.id === space)?.contexts;
  const resourceOf = (space: string, { group, resource }: Gvr) => {
    const found = discovery.last(space);
    return found?.state === "ready"
      ? found.value.find(
          (each) => each.gvr.group === group && each.gvr.resource === resource,
        )
      : undefined;
  };
  const path = (space: string, ...rest: readonly (string | undefined)[]) => {
    const contexts = contextsOf(space);
    return contexts === undefined
      ? undefined
      : [
          contexts.join(" + "),
          ...rest.filter((part) => part !== undefined),
        ].join(SEPARATOR);
  };
  const objectPath = (
    space: string,
    gvr: Gvr,
    namespace: string | undefined,
    name: string,
    ...rest: readonly string[]
  ) =>
    path(
      space,
      namespace,
      resourceOf(space, gvr)?.kind ?? gvr.resource,
      name,
      ...rest,
    );

  const at = (input: ObjectInput | undefined) =>
    input && objectPath(input.space, input.gvr, input.namespace, input.name);
  const object = (uri: string) => at(parseObjectUri(uri));
  const manifest = (uri: string) => {
    const input = parseManifestUri(uri);
    return input && path(input.space);
  };
  const draft = (uri: string) => {
    const input = parseDraftUri(uri);
    const proposal = input && drafts.proposal(uri);
    return (
      input &&
      proposal &&
      path(input.space, proposal.namespace, proposal.kind?.kind, proposal.name)
    );
  };

  return {
    list: (uri: string) => {
      const input = parseListUri(uri);
      if (!input) return undefined;
      const { space, gvr, namespaces = spaces.state(space).namespaces } = input;
      const scope = scopeWords(namespaces).all;
      return path(
        space,
        resourceOf(space, gvr)?.namespaced === false ? undefined : scope,
        isHelmList(gvr)
          ? "Helm releases"
          : (editors.title(uri) ?? gvr.resource),
      );
    },
    object,
    release: (uri: string) => {
      const input = parseHelmUri(uri);
      return (
        input &&
        path(
          input.space,
          input.namespace,
          "Helm release",
          input.name,
          ...(input.revision === undefined
            ? []
            : [`r${String(input.revision)}`]),
        )
      );
    },
    logs: (uri: string) => at(parseLogsUri(uri)),
    exec: (uri: string) => {
      const input = parseExecUri(uri);
      return (
        input &&
        objectPath(
          input.space,
          PODS,
          input.namespace,
          input.pod,
          input.container,
        )
      );
    },
    debug: (uri: string) => {
      const input = parseDebugUri(uri);
      return (
        input &&
        objectPath(input.space, PODS, input.namespace, input.pod, "debug")
      );
    },
    terminal: (uri: string) => {
      const input = parseTerminalUri(uri);
      return input && contextsOf(input.space)?.[0];
    },
    manifest,
    draft,
    forward: (forward: Forward) =>
      path(
        forward.target.space,
        forward.target.namespace,
        forward.kind,
        forward.target.name,
        portWords(forward),
      ),
    diff: (uri: string) => {
      const input = parseDiffUri(uri);
      if (!input) return undefined;
      const side = (editor: string) =>
        object(editor) ?? manifest(editor) ?? draft(editor);
      if (input.kind === "release") {
        return path(
          input.release.space,
          input.release.namespace,
          "Helm release",
          input.release.name,
          `r${String(input.from)} ↔ r${String(input.to)}`,
        );
      }
      if (input.kind === "rollback" || input.kind === "revisions") {
        const workload = parseObjectUri(input.editor);
        return (
          workload &&
          objectPath(
            workload.space,
            workload.gvr,
            workload.namespace,
            workload.name,
            input.kind === "rollback"
              ? input.revision
              : `${input.from} ↔ ${input.to}`,
          )
        );
      }
      if (input.kind !== "objects") return side(input.editor);
      const [left, right] = [side(input.left), side(input.right)];
      return left && right ? `${left} ↔ ${right}` : undefined;
    },
  };
}
