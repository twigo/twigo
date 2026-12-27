import type { ReactNode } from "react";
import { CircleAlert, FolderOpen, Search, SearchX } from "lucide-react";
import {
  Button,
  cn,
  EmptyState,
  LinkButton,
  SearchField,
  Skeleton,
} from "@twigo/ui";
import { ErrorMessage, ownName, SpaceTile } from "@twigo/workbench";
import { ViewStatus } from "../ViewStatus";
import { matches, shelve, type Entry } from "./entries";
import { FeatureCard } from "./FeatureCard";
import { InstalledCard } from "./InstalledCard";
import { PAGE_TITLE } from "./parts";
import { StoreTile } from "./StoreTile";
import type { Page } from "./usePage";

const REFERENCE = "https://github.com/twigo/twigo/blob/main/docs/extensions.md";

const GRID = "grid gap-3 @xl:grid-cols-2 @4xl:grid-cols-3";

/**
 * The page's list: what the store offers for the active cluster, what is
 * installed, the rest of the store, and at the end the person's own folder.
 */
export function Store({ page }: { page: Page }) {
  const { uri, pages, extensions, space, served, waiting, workbench } = page;
  const set = extensions.current;
  const { typed, added } = pages.get(uri);
  const shelf = set && shelve(set, served, added);
  const searched = <T extends Entry>(entries: readonly T[] = []) =>
    entries.filter((entry) => matches(entry, typed));
  const fitting = searched(shelf?.fitting);
  const installed = searched(shelf?.installed);
  const others = searched(shelf?.others);
  const stocked = set !== undefined && set.offered !== null;
  // Until the store and the cluster have answered, what of the store goes
  // where is not known.
  const reading =
    !extensions.failure &&
    (stocked ? waiting : extensions.unreachable === undefined);
  const nothing = fitting.length + installed.length + others.length === 0;
  return (
    <div className="mx-auto grid max-w-[1200px] gap-7 px-7 py-5.5">
      <header className="flex flex-wrap items-end justify-between gap-x-6 gap-y-3">
        <div className="grid gap-0.5">
          <h1 className={PAGE_TITLE}>Extensions</h1>
          <p className="text-support">
            Each one teaches Twigo to read something your clusters run
          </p>
        </div>
        <SearchField
          label="Search extensions"
          placeholder="Search extensions"
          icon={Search}
          value={typed}
          onChange={(next) => {
            pages.set(uri, { typed: next });
          }}
          className="h-8 w-64 px-2.5 text-body"
        />
      </header>
      {extensions.failure && (
        <ViewStatus
          status={{ state: "error", error: extensions.failure }}
          what="extensions"
        />
      )}
      {!reading && space && fitting.length > 0 && (
        <Group
          title={
            <>
              For <SpaceTile space={space} size="sm" /> {ownName(space.name)}
            </>
          }
        >
          <div
            className={cn(
              "grid gap-3",
              fitting.length > 1 && "@3xl:grid-cols-2",
            )}
          >
            {fitting.map((entry) => (
              <FeatureCard
                key={entry.name}
                entry={entry}
                page={page}
                wide={fitting.length === 1}
              />
            ))}
          </div>
        </Group>
      )}
      {installed.length > 0 && (
        <Group title="Installed">
          <div className={GRID}>
            {installed.map((entry) => (
              <InstalledCard key={entry.name} entry={entry} page={page} />
            ))}
          </div>
        </Group>
      )}
      {!stocked && extensions.unreachable && (
        <EmptyState
          density="inline"
          variant="warn"
          icon={CircleAlert}
          role="status"
          className="px-0"
        >
          <ErrorMessage
            error={extensions.unreachable}
            lead="The store could not be reached: "
          />
          <LinkButton
            className="ml-2"
            onClick={() => {
              extensions.refresh();
            }}
          >
            Try again
          </LinkButton>
        </EmptyState>
      )}
      {reading && (
        <div aria-busy className="grid gap-3">
          <Skeleton className="h-4 w-32" />
          <div className={GRID}>
            {[0, 1, 2].map((place) => (
              <Skeleton key={place} className="h-40 rounded-lg" />
            ))}
          </div>
        </div>
      )}
      {!reading && others.length > 0 && (
        <Group title={served ? "For other clusters" : "All"}>
          <div className={GRID}>
            {others.map((entry) => (
              <StoreTile key={entry.name} entry={entry} page={page} />
            ))}
          </div>
        </Group>
      )}
      {typed !== "" && nothing && !reading && (
        <EmptyState
          icon={SearchX}
          title="No extension matches"
          className="py-10"
        />
      )}
      <footer className="flex flex-wrap items-center gap-x-4 gap-y-2 border-t border-border-subtle pt-4 text-xs text-support">
        <Button
          variant="outline"
          size="sm"
          onClick={() => {
            extensions.reveal(null);
          }}
        >
          <FolderOpen aria-hidden />
          Open Folder
        </Button>
        <LinkButton
          onClick={() => {
            workbench.openUrl(REFERENCE);
          }}
        >
          How to write one
        </LinkButton>
        {set?.folder && (
          <span className="font-mono wrap-anywhere">{set.folder}</span>
        )}
      </footer>
    </div>
  );
}

function Group({ title, children }: { title: ReactNode; children: ReactNode }) {
  return (
    <section className="grid gap-3">
      <h2 className="flex items-center gap-1.5 text-body font-semibold text-strong">
        {title}
      </h2>
      {children}
    </section>
  );
}
