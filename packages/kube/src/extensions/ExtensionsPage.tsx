import { useEffect, type ReactNode } from "react";
import {
  useEditorShown,
  useFocusTarget,
  useHandOnFocus,
  type EditorProps,
} from "@twigo/workbench";
import type { ListServices } from "../services";
import { entryOf, isListed } from "./entries";
import { ExtensionDetails } from "./ExtensionDetails";
import type { ExtensionPages } from "./page";
import { Store } from "./Store";
import { usePage } from "./usePage";

/** The extensions of the store and of the person's folder, or the page of one of them. */
export function ExtensionsPage({
  uri,
  services,
  pages,
}: EditorProps & { services: ListServices; pages: ExtensionPages }) {
  const page = usePage(uri, services, pages);
  const { extensions } = services;
  const [, root] = useFocusTarget(uri);
  const shown = useEditorShown();
  useEffect(() => {
    if (shown) extensions.refresh();
  }, [extensions, shown]);
  const set = extensions.current;
  const { opened } = pages.get(uri);
  const entry = set && opened !== undefined ? entryOf(set, opened) : undefined;
  const listed = entry && isListed(entry) ? entry : undefined;
  const gone = set !== undefined && opened !== undefined && !entry;
  useEffect(() => {
    if (gone) pages.set(uri, { opened: undefined });
  }, [pages, uri, gone]);
  return (
    <div
      ref={root}
      tabIndex={-1}
      className="@container relative h-full overflow-x-hidden overflow-y-auto bg-editor outline-none"
    >
      <View key={listed?.name ?? ""}>
        {listed ? (
          <ExtensionDetails entry={listed} page={page} />
        ) : (
          <Store page={page} />
        )}
      </View>
    </div>
  );
}

/** Opens a view at the top of the scroller the views share. */
const atTop = (view: HTMLElement | null) => {
  if (view?.parentElement) view.parentElement.scrollTop = 0;
};

/** One of the page's views, which hands its focus to the page as it goes. */
function View({ children }: { children: ReactNode }) {
  const ref = useHandOnFocus<HTMLDivElement>();
  return (
    <div ref={atTop} className="contents">
      <div ref={ref} className="contents">
        {children}
      </div>
    </div>
  );
}
