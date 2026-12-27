import { ChevronRight } from "lucide-react";
import type { ExtensionPreview, PreviewRow, RowHealth } from "@twigo/protocol";
import {
  Callout,
  cn,
  Count,
  PropertyList,
  StatusDot,
  type Tone,
} from "@twigo/ui";
import { CAPTIONS } from "../list/items";
import { Sentence, ValueView } from "../object/values";

const DOT: Readonly<Record<RowHealth, Tone>> = {
  failing: "error",
  pending: "warn",
  healthy: "ok",
  finished: "idle",
};

function HealthDot({ health }: { health: RowHealth | null }) {
  return health === null ? (
    <StatusDot tone="idle" />
  ) : (
    <StatusDot tone={DOT[health]} label={CAPTIONS[health]} />
  );
}

/** A preview's values open nothing. */
const ignore = () => undefined;

/**
 * A corner of Twigo's window as the extension would fill it: the list of its
 * main kind, the worst rows first.
 */
export function Preview({
  preview: { yours, total, counts, rows },
  title,
  className,
}: {
  preview: ExtensionPreview;
  title: string;
  className?: string;
}) {
  return (
    <div
      className={cn(
        "flex flex-col overflow-hidden bg-editor transition-opacity duration-200 starting:opacity-0",
        className,
      )}
    >
      <div className="flex h-9 shrink-0 items-center gap-2 border-b border-border-subtle px-3.5">
        <span className="font-semibold text-strong">{title}</span>{" "}
        <span className="text-xs text-support tabular-nums">
          {total.toLocaleString("en")}
        </span>{" "}
        <span className="ml-auto flex items-center gap-3 text-xs text-support">
          {yours ? (
            <>
              {counts && counts.failing > 0 && (
                <span>
                  <Count value={counts.failing} tone="error" /> failing
                </span>
              )}{" "}
              {counts && counts.pending > 0 && (
                <span>
                  <Count value={counts.pending} tone="warn" /> pending
                </span>
              )}
            </>
          ) : (
            "Example"
          )}
        </span>
      </div>
      <ul className="grid py-1">
        {rows.map(({ name, health, overview }, index) => (
          <li
            // Two examples can be of one object.
            key={index}
            className="grid h-8 grid-cols-[minmax(0,2fr)_minmax(0,3fr)] items-center gap-3 px-3.5"
          >
            <span className="flex min-w-0 items-center gap-2">
              <HealthDot health={health} />
              <span className="truncate text-content">{name}</span>
            </span>{" "}
            <span className="truncate text-support">
              <Sentence spans={overview.header.sentence} />
            </span>
          </li>
        ))}
      </ul>
    </div>
  );
}

/**
 * The first row's page as the extension would write it: its finding, its
 * vitals and the titles of the sections it adds. `floating` over the list it
 * is a glance, of the finding alone.
 */
export function FirstRow({
  row: { name, health, overview },
  floating = false,
}: {
  row: PreviewRow;
  floating?: boolean;
}) {
  const { header, sections } = overview;
  const [finding] = sections
    .flatMap(({ blocks }) => blocks)
    .flatMap((block) => (block.type === "diagnostics" ? block.findings : []));
  return (
    <div
      className={cn(
        "gap-2.5 px-3.5 py-3",
        floating
          ? "absolute right-5 bottom-0 hidden w-[min(400px,72%)] rounded-t-lg bg-popover pb-4 shadow-[0_0_0_1px_var(--border),var(--shadow-lg)] transition-[opacity,translate] duration-300 ease-[var(--ease-out)] @3xl:grid starting:translate-y-3 starting:opacity-0"
          : "grid border-t border-border-subtle bg-editor",
      )}
    >
      <span className="flex min-w-0 items-center gap-2">
        <HealthDot health={health} />
        <span className="font-semibold text-strong">{name}</span>
        {!finding && (
          <span className="truncate text-support">
            {" "}
            <Sentence spans={header.sentence} />
          </span>
        )}
      </span>
      {finding && (
        <Callout
          tone={finding.tone === "danger" ? "error" : "warn"}
          title={finding.title}
        >
          {finding.detail.length > 0 && (
            <p className={cn("text-content", floating && "text-xs")}>
              <Sentence spans={finding.detail} />
            </p>
          )}
          {finding.message !== null && (
            <p
              className={cn("line-clamp-3 text-content", floating && "text-xs")}
            >
              {finding.message}
            </p>
          )}
        </Callout>
      )}
      {!floating && header.vitals.length > 0 && (
        <PropertyList
          items={header.vitals.map(({ label, value, note }) => ({
            key: label,
            label,
            value: (
              <span className="block truncate">
                {value.type === "link" ? (
                  value.text
                ) : (
                  <ValueView value={value} onOpen={ignore} compact />
                )}
                {note.length > 0 && (
                  <span className="text-support">
                    {" "}
                    <Sentence spans={note} />
                  </span>
                )}
              </span>
            ),
          }))}
          className="[--label-column:112px]"
        />
      )}
      {!floating &&
        sections
          .filter(({ id }) => id.startsWith("extension."))
          .map(({ id, title }) => (
            <span
              key={id}
              className="flex h-6 items-center gap-1 font-semibold text-strong not-last:border-b not-last:border-border-subtle"
            >
              <ChevronRight aria-hidden className="size-3 text-support" />
              {title}
            </span>
          ))}
    </div>
  );
}
