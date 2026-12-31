import { useEffect } from "react";
import type {
  ExtensionKind,
  ExtensionPreview,
  PreviewExtension,
  PreviewOf,
} from "@twigo/protocol";
import { useChanges, useEditorShown, useWorkbench } from "@twigo/workbench";
import { isSectioned, kindKey, likelyResource, pluralTitle } from "../kinds";
import { refResource } from "../object/useObject";
import type { ListServices } from "../services";
import { listUri } from "../uri";
import { addedBy, type Allowed } from "./allowed";
import { mainKind, type Listed } from "./entries";
import type { ExtensionPages } from "./page";

/** What the parts of the page at `uri` read and do over the active space. */
export function usePage(
  uri: string,
  { extensions, discovery }: ListServices,
  pages: ExtensionPages,
) {
  const workbench = useWorkbench();
  const { spaces, editors } = workbench;
  useChanges(extensions.changes);
  useChanges(discovery.changes);
  useChanges(spaces.changes);
  useChanges(pages.changes);
  const space = spaces.active;
  const discovered = space && discovery.last(space.id);
  const served = discovered?.state === "ready" ? discovered.value : undefined;
  /** The cluster has not said what it serves, and may yet answer at once. */
  const waiting =
    space !== undefined &&
    discovered === undefined &&
    !discovery.slow(space.id);
  const find = (kind: ExtensionKind) =>
    served?.find(({ gvr }) => kindKey(gvr) === kindKey(kind));
  /** What the side bar calls a kind, or will once its extension is installed. */
  const title = (kind: ExtensionKind) =>
    extensions.places.get(kindKey(kind))?.title ??
    (isSectioned(kind) ? undefined : kind.place?.title) ??
    pluralTitle(kind.kind, kind.resource);
  /** What the objects an extension may write are called: as it or the cluster names them, else by their kind. */
  const written = (
    kinds: readonly ExtensionKind[],
    { group, kind }: Allowed,
  ) => {
    const own = kinds.find(
      (spoken) => spoken.group === group && spoken.kind === kind,
    );
    if (own) return title(own);
    const found = served && refResource(served, { group, kind });
    return pluralTitle(kind, found?.gvr.resource ?? likelyResource(kind));
  };
  return {
    uri,
    pages,
    extensions,
    workbench,
    space,
    served,
    waiting,
    /**
     * What a preview of `kind` looks at: the space's objects of it, null
     * where its cluster serves none or is slow to say, undefined while it may
     * yet say at once.
     */
    previewOf: (
      kind: ExtensionKind | undefined,
    ): PreviewOf | null | undefined => {
      if (space === undefined) return null;
      if (waiting) return undefined;
      const found = kind && find(kind);
      return found
        ? {
            space: space.id,
            namespaces: [...spaces.state(space.id).namespaces],
            gvr: found.gvr,
            namespaced: found.namespaced,
          }
        : null;
    },
    title,
    written,
    /** `0.2.0 is out`, with what that version may write that the installed one may not. */
    update: ({ name, about, newer }: Listed) => {
      const offered = extensions.offered(name)?.about.kinds ?? [];
      const added = addedBy(about.kinds, offered).map(
        (allowed) => `${allowed.verb} ${written(offered, allowed)}`,
      );
      const out = `${String(newer)} is out`;
      return added.length > 0
        ? `${out}, which can also ${added.join(", ")}`
        : out;
    },
    /** What opens a kind's list, where the active cluster serves it. */
    open: (kind: ExtensionKind) => {
      const found = find(kind);
      return (
        space &&
        found &&
        (() => {
          editors.open(listUri({ space: space.id, gvr: found.gvr }));
        })
      );
    },
    /** Installs from this page, which keeps the card where it stands. */
    install: (name: string) => {
      pages.set(uri, { added: new Set([...pages.get(uri).added, name]) });
      extensions.install(name);
    },
    /** Shows the page of an extension in the list's place, or with none the list. */
    show: (name: string | undefined) => {
      pages.set(uri, { opened: name });
    },
  };
}

export type Page = ReturnType<typeof usePage>;

/**
 * The preview of an extension over the space's objects, asked again as it
 * comes into view and as the extensions change: undefined while the first is
 * on its way, null where there is nothing to show.
 */
export function usePreview(
  { uri, pages, extensions, previewOf }: Page,
  { name, about }: Listed,
): ExtensionPreview | null | undefined {
  const shown = useEditorShown();
  const set = extensions.current;
  const { forgotten } = pages;
  const of = previewOf(mainKind(about));
  const asked =
    of === undefined
      ? undefined
      : JSON.stringify({ name, of } satisfies PreviewExtension);
  useEffect(() => {
    if (shown && asked !== undefined) pages.ask(uri, asked);
  }, [pages, uri, asked, shown, set, forgotten]);
  return asked === undefined ? undefined : pages.preview(uri, asked);
}
