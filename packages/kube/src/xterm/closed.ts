import { parseAddress, type Workbench } from "@twigo/workbench";

/**
 * Tells whether the editor at `uri`, or its cluster, closes from now until
 * `stop`, so that a session whose answer comes after the person closed either
 * is closed too and does not open the tab again.
 */
export function watchClose(
  { editors, spaces }: Pick<Workbench, "editors" | "spaces">,
  uri: string,
): { readonly closed: boolean; readonly stop: () => void } {
  let closed = false;
  const stops = [
    editors.onClose((each) => {
      if (each === uri) closed = true;
    }),
    spaces.onClose((space) => {
      if (parseAddress(uri)?.space === space) closed = true;
    }),
  ];
  return {
    get closed() {
      return closed;
    },
    stop: () => {
      for (const stop of stops) stop();
    },
  };
}
