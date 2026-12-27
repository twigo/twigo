import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { ChevronDown, ListFilter, ListTree, Pin, PinOff } from "lucide-react";
import { showsRows, type Column, type IpcError } from "@twigo/protocol";
import {
  ActionDropdown,
  cn,
  Count,
  IconButton,
  Popover,
  PopoverContent,
  PopoverTrigger,
  SearchField,
  Segmented,
  StatusDot,
  TriggerButton,
  useWidth,
  type SegmentedItem,
} from "@twigo/ui";
import {
  stripKept,
  useActionRoom,
  useChanges,
  useWorkbench,
} from "@twigo/workbench";
import {
  byHealth,
  columnRule,
  healthWords,
  hasHealth,
  type Health,
} from "../columns";
import { servedAs } from "../discovery";
import { groupedBy } from "../presets";
import type { ListServices } from "../services";
import { parseListUri, type ListInput } from "../uri";
import { ListNotes } from "./ListNotes";
import {
  isTrouble,
  listNotes,
  NOTES_FOLDS,
  rowsOf,
  type ListNote,
  type NotesFold,
} from "./notes";
import { pinOf } from "./pin";
import { asideOf, stageFor } from "./stages";

const ORDER: readonly Health[] = ["error", "warn", "ok"];

/** Why the text is no regex, in a line: the parser's own last words. */
function textProblem({ message }: IpcError): string {
  const said = /\nerror: (.+)$/.exec(message)?.[1];
  return said === undefined ? message : `Not a regex: ${said}`;
}

/**
 * What the actions give up as their room narrows, one more at each stage: the
 * note of an extension the store offers, the filter field's key hint, the Group
 * button's label, the words of what the list says of itself, the filter field
 * for an icon button, the words of trouble, the health filter for the choice it
 * is on. Trouble outlasts the field: without its words the rows read as all
 * there are, while the icon and its key still open the filter.
 */
const STAGES = {
  offer: 1,
  keys: 2,
  group: 3,
  notes: 4,
  filter: 5,
  trouble: 6,
  health: 7,
} as const;

const foldAt = (stage: number): NotesFold =>
  stage >= STAGES.trouble ? 2 : stage >= STAGES.notes ? 1 : 0;

/** What the list says of itself takes in the row, with the row's gap after it, `gap-2`. */
const taking = (notes: HTMLElement | null | undefined) =>
  notes ? notes.offsetWidth + 8 : 0;

/** A health choice with its count written as the trigger shows it: `Failing 3`. */
const counted = ({ label, count }: SegmentedItem<Health | "all">) =>
  `${label} ${(count ?? 0).toLocaleString("en")}`;

const ICON_BUTTON =
  "flex size-6 shrink-0 items-center justify-center rounded-md text-support outline-none hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)] data-[state=open]:bg-row-hover";

/**
 * What a list editor shows at the right of its group's tab strip
 * (ARCHITECTURE 4.4): what it says of itself, its health as one control, its
 * text filter, its grouping, and the pin that keeps it in the side bar.
 */
export function ListActions({
  uri,
  services,
}: {
  uri: string;
  services: ListServices;
}) {
  const input = parseListUri(uri);
  if (!input) return null;
  return <Actions uri={uri} input={input} services={services} />;
}

function Actions({
  uri,
  input,
  services,
}: {
  uri: string;
  input: ListInput;
  services: ListServices;
}) {
  const { commands, editors, keybindings, keys, spaces, spaceStatus } =
    useWorkbench();
  const { states, statuses, presets, pinned, discovery, extensions } = services;
  useChanges(spaceStatus.changes);
  useChanges(states.changes);
  useChanges(states.strip);
  useChanges(statuses.changes);
  useChanges(presets.changes);
  useChanges(pinned.changes);
  useChanges(discovery.changes);
  useChanges(extensions.changes);
  useChanges(keybindings.changes);
  useChanges(spaces.changes);
  const list = statuses.get(uri);
  const field = useRef<HTMLInputElement>(null);
  const fieldBox = useRef<HTMLDivElement>(null);
  const wanted = states.wantsFocus(uri);
  const strip = useActionRoom();
  const { room } = strip;
  const kept = stripKept(editors.sharesGroupWithPermanent(uri));
  const aside = asideOf(
    states.inspector(uri),
    strip,
    Math.max(0, states.stripMin(uri) - kept),
  );
  const { gvr } = input;
  const shows = list !== undefined && showsRows(list.status);
  const counts =
    list && hasHealth(list.columns) ? byHealth(list.counts) : undefined;
  const { typed, health: picked, refusal } = states.asked(uri, input);
  const grouped = groupedBy(gvr, presets.get(gvr));
  const groupable = (list?.columns ?? []).filter(
    (candidate) => columnRule(gvr, candidate).groups,
  );
  const grouping = groupable.find(
    (candidate) => candidate.name === grouped,
  )?.name;
  const find = keybindings.primary("list.find");
  const found = discovery.last(input.space);
  const resource =
    found?.state === "ready" ? servedAs(found.value, gvr) : undefined;
  const notes = list
    ? listNotes(list, gvr, spaceStatus.line !== undefined)
    : [];
  const offered = shows ? extensions.offerFor(gvr) : undefined;
  const offer: ListNote | undefined = offered && {
    text: `Extension for ${offered.about.title}`,
    open: () => {
      extensions.follow(offered.name);
      void commands.execute("workbench.action.extensions", keys.lookup(null));
    },
  };
  const offering = offer ? [...notes, offer] : notes;
  const groupBy = (column: Column) => ({
    id: column.name,
    label: column.name,
    checked: grouped === column.name,
    run: () => {
      presets.groupBy(gvr, column.name);
    },
  });
  const workload = groupable.find((column) => column.kind === "workload");
  const rows = list && resource && rowsOf(list, resource);
  const pin = pinOf(services, spaces, uri);
  const isPinned = pin !== undefined && pinned.has(input.space, pin.uri);

  const words = healthWords(gvr);
  const digits = states.countDigits(uri);
  const items: SegmentedItem<Health | "all">[] = counts
    ? [
        {
          value: "all",
          label: "All",
          // Counts come before the health filter, so they sum to every row.
          count: list?.counts.reduce((sum, { count }) => sum + count, 0),
          digits: digits.all,
        },
        ...ORDER.flatMap((health) => {
          const label = words[health]?.title;
          return label === undefined
            ? []
            : [
                {
                  value: health,
                  label,
                  count: counts[health],
                  digits: digits[health],
                  ...(health !== "ok" && { tone: health }),
                },
              ];
        }),
      ]
    : [];
  const choose = (value: Health | "all") => {
    states.setHealth(uri, value === "all" ? null : value);
  };
  const current = items.find((item) => item.value === (picked ?? "all"));
  const problem = refusal && textProblem(refusal.error);
  // The text changes the counts: each keeps the room it took while the text
  // was empty. A list opened with a text has seen none, so its stage is held
  // while the field has the focus, below.
  useLayoutEffect(() => {
    if (typed !== "" || items.length === 0) return;
    states.seeCountDigits(
      uri,
      Object.fromEntries(
        items.map(({ value, count }) => [value, String(count ?? 0).length]),
      ),
    );
  });

  const [row, setRow] = useState<HTMLDivElement | null>(null);
  // What the list says of itself, as it shows, and at each of its folds.
  const shown = useRef<HTMLDivElement>(null);
  const copies = useRef<(HTMLDivElement | null)[]>([]);
  const offeringCopy = useRef<HTMLDivElement>(null);
  // What each stage's row takes, less what the list says of itself.
  const rests = useRef<number[]>([]);
  const [stage, setStage] = useState(0);
  const [filtering, setFiltering] = useState(false);
  const [focusMoves, setFocusMoves] = useState(0);
  const iconFilter = stage >= STAGES.filter;
  // What besides the stage and the room changes the row's width: a count
  // gaining a digit, the choice the health filter names, the grouping the
  // Group button names, what the list says of itself.
  const fit = JSON.stringify([
    items.map(({ count }) => String(count ?? 0).length),
    digits,
    current?.value,
    grouping,
    groupable.length > 0,
    offering.map(({ text }) => text),
    rows,
  ]);
  const taken = useWidth(row);
  // What the last stage shows once the list shows its rows: the health
  // choice with its count's room, and the Group button.
  const last = JSON.stringify([
    current?.value,
    current && Math.max(current.digits ?? 0, String(current.count ?? 0).length),
    groupable.length > 0,
  ]);
  const lastMeasured = useRef<string>(undefined);
  const back = useRef<number>(undefined);
  // A stage's width is read as it shows, before it paints. While the field
  // or its Clear button has the focus no stage moves, since the text changes
  // the counts' width and a stage that moved would shift the field under the
  // caret, or replace it and take the focus with it. While the filter's
  // popover is open the filter stays an icon, wherever the focus is in it.
  // The last stage's width is the least a list beside docked details keeps
  // for its strip, so it is read as soon as the row shows what it will, on a
  // turn to that stage and back that never paints, once nothing in the row
  // has the focus that the turn would take.
  useLayoutEffect(() => {
    if (room === undefined || !row) return;
    rests.current[stage] = row.offsetWidth - taking(shown.current);
    if (stage === STAGES.health && shows) lastMeasured.current = last;
    const needs = rests.current.map(
      (rest, at) =>
        rest +
        taking(
          (at < STAGES.offer ? offeringCopy.current : null) ??
            copies.current[foldAt(at)],
        ),
    );
    const least = needs[STAGES.health];
    if (least !== undefined) {
      states.setStripMin(uri, kept + least);
    }
    const focused = fieldBox.current?.contains(document.activeElement) === true;
    if (back.current !== undefined) {
      setStage(back.current);
      back.current = undefined;
      return;
    }
    const busy = focused || row.contains(document.activeElement) || wanted;
    if (shows && lastMeasured.current !== last && !busy) {
      back.current = stage;
      setStage(STAGES.health);
      return;
    }
    const next = stageFor(needs, stage, room - aside, STAGES.health);
    const settled = focused
      ? stage
      : filtering
        ? Math.max(next, STAGES.filter)
        : next;
    if (settled !== stage) setStage(settled);
  }, [
    row,
    room,
    aside,
    stage,
    taken,
    fit,
    focusMoves,
    filtering,
    shows,
    last,
    wanted,
    kept,
    states,
    uri,
  ]);
  if (wanted && iconFilter && !filtering) setFiltering(true);
  useEffect(() => {
    if (!wanted) return;
    if (!iconFilter) field.current?.focus();
    states.focused(uri);
  }, [wanted, iconFilter, states, uri]);

  const filter = (inPopover: boolean) => (
    <div ref={fieldBox} className="contents">
      <SearchField
        label="Filter rows"
        placeholder="Filter, !not, /regex/"
        value={typed}
        error={problem}
        onChange={(next) => {
          states.setText(uri, next);
        }}
        {...(inPopover && {
          onEnter: () => {
            setFiltering(false);
          },
        })}
        {...(find &&
          stage < STAGES.keys && { keys: keybindings.label(find.presses) })}
        inputRef={field}
        className={inPopover ? "w-full" : "w-58"}
      />
    </div>
  );

  const said = { notes, rows };
  return (
    <div
      ref={setRow}
      style={{ marginRight: aside }}
      onFocus={() => {
        setFocusMoves((moves) => moves + 1);
      }}
      onBlur={() => {
        setFocusMoves((moves) => moves + 1);
      }}
      className="relative flex shrink-0 items-center gap-2"
    >
      {(offering.length > 0 || rows) && (
        <>
          <ListNotes
            notes={stage < STAGES.offer ? offering : notes}
            rows={rows}
            fold={foldAt(stage)}
            ref={shown}
          />
          <div aria-hidden inert className="invisible absolute top-0 right-0">
            {NOTES_FOLDS.map((fold) => (
              <ListNotes
                key={fold}
                {...said}
                fold={fold}
                copy
                ref={(copy) => {
                  copies.current[fold] = copy;
                }}
              />
            ))}
            {offer && (
              <ListNotes
                notes={offering}
                rows={rows}
                fold={0}
                copy
                ref={offeringCopy}
              />
            )}
          </div>
        </>
      )}
      {shows &&
        counts &&
        current &&
        (stage < STAGES.health ? (
          <Segmented
            label="Rows by health"
            items={items}
            value={picked ?? "all"}
            onChange={choose}
          />
        ) : (
          <ActionDropdown
            label="Rows by health"
            choice={counted(current)}
            actions={[
              items.map((item) => ({
                id: item.value,
                label: counted(item),
                checked: item.value === current.value,
                run: () => {
                  choose(item.value);
                },
              })),
            ]}
          >
            <TriggerButton>
              {current.tone && current.tone !== "ok" && (
                <StatusDot tone={current.tone} />
              )}
              {current.label}
              {/* The row draws no space between them; text read off the page needs one. */}{" "}
              <Count
                value={current.count ?? 0}
                digits={current.digits}
                tone={
                  current.tone === "error" && (current.count ?? 0) > 0
                    ? "error"
                    : "idle"
                }
              />
              <ChevronDown aria-hidden className="size-3 text-support" />
            </TriggerButton>
          </ActionDropdown>
        ))}
      {iconFilter ? (
        <Popover open={filtering} onOpenChange={setFiltering}>
          <PopoverTrigger asChild>
            <button
              type="button"
              aria-label="Filter rows"
              className={cn(
                ICON_BUTTON,
                typed !== "" && "bg-row-active text-content",
              )}
            >
              <ListFilter aria-hidden className="size-3.5" />
            </button>
          </PopoverTrigger>
          <PopoverContent
            align="end"
            className="w-64 p-1.5"
            onEscapeKeyDown={(event) => {
              if (typed !== "") event.preventDefault();
            }}
          >
            {filter(true)}
          </PopoverContent>
        </Popover>
      ) : (
        filter(false)
      )}
      {groupable.length > 0 && (
        <ActionDropdown
          label="Group rows"
          choice={stage < STAGES.group ? grouping : undefined}
          title="Group by"
          actions={[
            [
              ...(workload ? [groupBy(workload)] : []),
              {
                id: "none",
                label: "None",
                checked: grouped === undefined,
                run: () => {
                  presets.groupBy(gvr, undefined);
                },
              },
              ...groupable.filter((column) => column !== workload).map(groupBy),
            ],
          ]}
        >
          {stage < STAGES.group ? (
            <button
              type="button"
              className="inline-flex h-6.5 items-center gap-1.5 rounded-md px-2 text-xs text-support outline-none hover:bg-row-hover hover:text-content focus-visible:shadow-[var(--focus-ring)] data-[state=open]:bg-row-hover"
            >
              <ListTree aria-hidden className="size-3.5" />
              {grouping ?? "Group"}
            </button>
          ) : (
            <button
              type="button"
              className={cn(
                ICON_BUTTON,
                grouping !== undefined && "bg-row-active text-content",
              )}
            >
              <ListTree aria-hidden className="size-3.5" />
            </button>
          )}
        </ActionDropdown>
      )}
      <IconButton
        icon={isPinned ? PinOff : Pin}
        label={isPinned ? "Unpin from the side bar" : "Pin to the side bar"}
        pressed={isPinned}
        onClick={() => {
          if (!pin) return;
          if (isPinned) pinned.unpin(input.space, pin.uri);
          else pinned.pin(input.space, pin);
        }}
      />
      {/* What is wrong and no more: how many rows have loaded moves with each batch. */}
      <p role="status" className="sr-only">
        {[...notes.filter(isTrouble).map(({ text }) => text), problem]
          .filter(Boolean)
          .join(", ")}
      </p>
    </div>
  );
}
