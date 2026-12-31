import { useLayoutEffect, type ReactNode, type RefObject } from "react";
import {
  isRefused,
  showsRows,
  type History,
  type ObjectRef,
  type ObjectSnapshot,
  type Tree,
} from "@twigo/protocol";
import { cn, EmptyState } from "@twigo/ui";
import { useClusterLine } from "@twigo/workbench";
import { NotRead, ViewStatus } from "../ViewStatus";
import { objectProblem, type ObjectProblem } from "../viewProblem";
import { Manifest } from "../edit/Manifest";
import { Coming } from "./Coming";
import { Events, Overview, type OverviewProps } from "./Overview";
import type { PageStates } from "./pageStates";
import { keepPlace } from "./place";
import { tabTitle, type ObjectTab } from "./tabs";

/** The one label column of an object's page, which every property list in it reads. */
export const LABEL_COLUMN = "[--label-column:112px]";

/**
 * One view of an object (ARCHITECTURE 4.3): its Overview, YAML, events, tree or
 * revisions, or why that view cannot show; the editor and the
 * details both draw an object through it.
 */
export function ObjectContent({
  tab,
  space,
  states,
  kind,
  pages,
  scroller,
  uri,
  object,
  address,
  snapshot,
  values,
  reveal,
  rowActions,
  yaml,
  kept,
  history,
  tree,
  onOpen,
  onLogs,
  onEvents,
  onReopen,
  fullPage,
}: {
  tab: ObjectTab;
  /** The object's space, which its Overview's live lists query. */
  space: string;
  states: OverviewProps["states"];
  /** The object's resource, `apps/deployments`. */
  kind: string;
  pages: PageStates;
  /** The page's own scroller, which takes the focus where the page does. */
  scroller: RefObject<HTMLDivElement | null>;
  uri: string;
  /** The object shown, as `namespace/name`. */
  object: string;
  /** The object's own address, which the commands on its revisions name. */
  address: string;
  snapshot: ObjectSnapshot;
  values: OverviewProps["values"];
  reveal?: OverviewProps["reveal"];
  rowActions?: OverviewProps["rowActions"];
  /** The YAML tab of an editor that edits; without it the tab is read-only, as the details show it. */
  yaml?: (json: string) => ReactNode;
  /**
   * The YAML tab of an object that has an edit, for when the object is gone,
   * cannot be read or has yet to come: the edit stays reachable, with the
   * problem, where there is one, in its bar.
   */
  kept?: (problem: ObjectProblem | undefined) => ReactNode;
  /** The History view of a workload, which draws its revisions. */
  history?: (history: History) => ReactNode;
  /** The Tree view, which fills the panel. */
  tree: (tree: Tree) => ReactNode;
  onOpen: (target: ObjectRef) => void;
  onLogs?: OverviewProps["onLogs"];
  onEvents: OverviewProps["onEvents"];
  onReopen?: () => void;
  /** The full page, whose sections open but the Metadata. */
  fullPage?: boolean;
}) {
  const overview = tab === "overview" && snapshot.overview !== undefined;
  // Another object of the kind opens where the last was left, which one of
  // its changes, drawn again, must not undo.
  useLayoutEffect(() => {
    const element = scroller.current;
    if (!overview || !element) return;
    return keepPlace(element, pages.place(uri), (place) => {
      pages.setPlace(uri, place);
    });
  }, [scroller, pages, uri, overview]);
  return (
    <div
      ref={scroller}
      role="tabpanel"
      aria-label={tabTitle(tab)}
      tabIndex={-1}
      className={cn(
        "h-full bg-editor outline-none",
        LABEL_COLUMN,
        tab === "yaml" || tab === "history"
          ? "overflow-hidden"
          : "overflow-auto",
        tab === "events" && "p-3 text-body",
      )}
    >
      {tab === "overview" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.overview !== undefined}
          onReopen={onReopen}
        >
          {snapshot.overview && (
            <Overview
              overview={snapshot.overview}
              space={space}
              states={states}
              kind={kind}
              object={object}
              address={address}
              pages={pages}
              uri={uri}
              onOpen={onOpen}
              values={values}
              reveal={reveal}
              rowActions={rowActions}
              onLogs={onLogs}
              onEvents={onEvents}
              usage={snapshot.usage}
              {...(fullPage !== undefined && { fullPage })}
            />
          )}
        </Shown>
      )}
      {tab === "yaml" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.manifest !== undefined}
          kept={kept}
          onReopen={onReopen}
        >
          {snapshot.manifest !== undefined &&
            (yaml?.(snapshot.manifest) ?? (
              <Manifest json={snapshot.manifest} />
            ))}
        </Shown>
      )}
      {tab === "events" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.events !== undefined}
          onReopen={onReopen}
        >
          {snapshot.events && <Events list={snapshot.events} />}
        </Shown>
      )}
      {tab === "history" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.history !== undefined}
          onReopen={onReopen}
        >
          {snapshot.history && history?.(snapshot.history)}
        </Shown>
      )}
      {tab === "tree" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.tree !== undefined}
          onReopen={onReopen}
        >
          {snapshot.tree && tree(snapshot.tree)}
        </Shown>
      )}
    </div>
  );
}

/** A part once it has come; before, a placeholder or why it cannot come. */
function Shown({
  snapshot,
  has,
  kept,
  onReopen,
  children,
}: {
  snapshot: ObjectSnapshot;
  has: boolean;
  kept?: (problem: ObjectProblem | undefined) => ReactNode;
  onReopen: (() => void) | undefined;
  children: ReactNode;
}) {
  const lined = useClusterLine();
  const { status } = snapshot;
  const found = objectProblem(snapshot);
  if (kept && (found || !has)) return kept(found);
  if (isRefused(status))
    return (
      <ViewStatus
        status={status}
        what="the object"
        {...(onReopen && { onRetry: onReopen })}
      />
    );
  if (found) return <EmptyState title="The object does not exist" />;
  if (!has && lined && !showsRows(status)) return <NotRead />;
  if (!has) return <Coming className="p-3" />;
  return children;
}
