import { useLayoutEffect, type ReactNode, type RefObject } from "react";
import {
  isRefused,
  showsRows,
  type History,
  type ObjectRef,
  type ObjectSnapshot,
  type Related,
  type RelatedObject,
} from "@twigo/protocol";
import {
  cn,
  CutInTheMiddle,
  EmptyState,
  LinkButton,
  Skeleton,
} from "@twigo/ui";
import {
  ErrorMessage,
  isClusterFailure,
  useClusterLine,
} from "@twigo/workbench";
import { NotRead, ViewStatus } from "../ViewStatus";
import { objectProblem, type ObjectProblem } from "../viewProblem";
import { Manifest } from "../edit/Manifest";
import { FLOOR } from "./headerStage";
import { Events, Overview, type OverviewProps } from "./Overview";
import type { PageStates } from "./pageStates";
import { keepPlace } from "./place";
import { tabTitle, type ObjectTab } from "./tabs";

/** The one label column of an object's page, which every property list in it reads. */
export const LABEL_COLUMN = "[--label-column:112px]";

/**
 * One view of an object (ARCHITECTURE 4.3): its Overview, YAML, events,
 * related objects or revisions, or why that view cannot show; the editor and the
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
  yaml,
  kept,
  history,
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
        (tab === "events" || tab === "related") && "p-3 text-body",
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
      {tab === "related" && (
        <Shown
          snapshot={snapshot}
          has={snapshot.related !== undefined}
          onReopen={onReopen}
        >
          {snapshot.related && (
            <RelatedView
              related={snapshot.related}
              onOpen={onOpen}
              clusterScoped={object.startsWith("/")}
            />
          )}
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

function Coming({ className }: { className?: string }) {
  return (
    <div aria-busy className={cn("flex flex-col gap-2", className)}>
      <Skeleton className="h-4 w-1/3" />
      <Skeleton className="h-4 w-1/2" />
    </div>
  );
}

/** An object's owners and the objects it owns, and what of those is not read. */
export function RelatedView({
  related,
  clusterScoped,
  onOpen,
}: {
  related: Related;
  /** Whether the object has no namespace: it may then own objects in any, which each says. */
  clusterScoped: boolean;
  onOpen: (target: ObjectRef) => void;
}) {
  return (
    <div className="flex flex-col gap-4">
      <RelatedList title="Owners">
        {related.owners.length === 0 ? (
          <None />
        ) : (
          <Rows>
            <Objects objects={related.owners} onOpen={onOpen} />
          </Rows>
        )}
      </RelatedList>
      <Owned related={related} clusterScoped={clusterScoped} onOpen={onOpen} />
    </div>
  );
}

/** What it owns: what was read, then each kind that was not, with why. */
function Owned({
  related: { owned, unavailable, listed },
  clusterScoped,
  onOpen,
}: {
  related: Related;
  clusterScoped: boolean;
  onOpen: (target: ObjectRef) => void;
}) {
  const lined = useClusterLine();
  const told = unavailable.filter(
    ({ error }) => !(lined && isClusterFailure(error.code)),
  );
  const unread = !listed || told.length < unavailable.length;
  return (
    <RelatedList title="Owns">
      {owned.length + told.length > 0 && (
        <Rows>
          <Objects
            objects={owned}
            showsNamespace={clusterScoped}
            onOpen={onOpen}
          />
          {told.map(({ group, kind, error }) => (
            <Row key={`${group}/${kind}`} kind={kind}>
              <span className="text-error">
                <ErrorMessage error={error} />
              </span>
            </Row>
          ))}
        </Rows>
      )}
      {unread &&
        (lined ? <p className="text-support">Not read yet.</p> : <Coming />)}
      {!unread && owned.length + told.length === 0 && <None />}
    </RelatedList>
  );
}

function RelatedList({
  title,
  children,
}: {
  title: string;
  children: ReactNode;
}) {
  return (
    <section aria-label={title}>
      <h3 className="mb-1 text-xs font-semibold text-support">{title}</h3>
      {children}
    </section>
  );
}

function None() {
  return <p className="text-support">None</p>;
}

/** Rows whose second column starts past the longest of their kinds. */
function Rows({ children }: { children: ReactNode }) {
  return (
    <ul className="grid grid-cols-[fit-content(50%)_minmax(0,1fr)] gap-x-2">
      {children}
    </ul>
  );
}

function Row({ kind, children }: { kind: string; children: ReactNode }) {
  return (
    <li className="col-span-full grid grid-cols-subgrid items-baseline">
      <span className="min-w-28 truncate text-support">{kind}</span> {children}
    </li>
  );
}

function Objects({
  objects,
  showsNamespace = false,
  onOpen,
}: {
  objects: readonly RelatedObject[];
  showsNamespace?: boolean;
  onOpen: (target: ObjectRef) => void;
}) {
  return objects.map(({ target, controller }) => (
    <Row
      key={`${target.group}/${target.kind}/${target.namespace ?? ""}/${target.name}`}
      kind={target.kind}
    >
      <span className="flex min-w-0 flex-wrap items-baseline gap-x-2">
        <LinkButton
          onClick={() => {
            onOpen(target);
          }}
          className="max-w-full truncate"
        >
          {target.name}
        </LinkButton>{" "}
        {showsNamespace && target.namespace !== null && (
          <span className="max-w-full text-support">
            <CutInTheMiddle
              inline
              text={target.namespace}
              floor={FLOOR}
              separator="-"
            />
          </span>
        )}{" "}
        {controller && <span className="text-xs text-support">controller</span>}
      </span>
    </Row>
  ));
}
