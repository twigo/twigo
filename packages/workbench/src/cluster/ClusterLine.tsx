import {
  Fragment,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
  type ReactNode,
} from "react";
import { KeyRound, TriangleAlert } from "lucide-react";
import type { ExecPlugin } from "@twigo/protocol";
import {
  Banner,
  Button,
  CutInTheMiddle,
  Popover,
  PopoverContent,
  PopoverTrigger,
  useCopy,
} from "@twigo/ui";
import { parseAddress } from "../editors/address";
import { ErrorCode } from "../ErrorMessage";
import { CopyIcon, SignInBody } from "../parts/credentials/SignIn";
import { Held } from "../parts/Held";
import { useHandOnFocus } from "../parts/useHandOnFocus";
import {
  useChanges,
  useEditorShown,
  useReturnFocus,
  useWorkbench,
} from "../react";
import { heldBetween, LineContext, settlesIn, type Holds } from "./line";
import {
  isRefusal,
  SIGN_IN,
  type ClusterTrouble,
  type Fix,
  type Word,
} from "./trouble";
import { useClusterTrouble } from "./useClusterTrouble";

/** How long a connection that failed is not said over rows that stay, since it may come back by itself. */
const PASSES_MS = 5_000;
/** How long Try again shows that it asks, however soon the cluster answers. */
const TRY_MS = 400;
/** What of a kubeconfig's path is never cut, its file's name among it. */
const PATH_FLOOR = 24;

interface Words {
  readonly trouble: ClusterTrouble;
  readonly holds: Holds;
  readonly since: number | undefined;
}

/**
 * A view of a cluster, with a line along its top that says why no request
 * reaches the cluster and what to do, while that lasts (ARCHITECTURE 6.2).
 * The view keeps its place in the tree as the line comes and goes.
 */
export function ClusterLine({
  uri,
  children,
}: {
  uri: string;
  children: ReactNode;
}) {
  const space = parseAddress(uri)?.space;
  const { spaceStatus, credentials } = useWorkbench();
  const found = useClusterTrouble(space);
  const { lostAt, since } =
    (space === undefined ? undefined : spaceStatus.get(space)) ?? {};
  const shown = useEditorShown();
  const [views, setViews] = useState<ReadonlyMap<string, Holds>>(
    () => new Map(),
  );
  const tell = useCallback((view: string, value: Holds | undefined) => {
    setViews((current) => {
      if (current.get(view) === value) return current;
      const next = new Map(current);
      if (value === undefined) next.delete(view);
      else next.set(view, value);
      return next;
    });
  }, []);
  const holds = heldBetween([...views.values()]);
  const due =
    found?.passes && holds !== "nothing" && lostAt !== undefined
      ? lostAt + PASSES_MS
      : undefined;
  const [passed, setPassed] = useState(false);
  if (passed && due === undefined) setPassed(false);
  useEffect(() => {
    if (due === undefined) return;
    const timer = setTimeout(
      () => {
        setPassed(true);
      },
      Math.max(0, due - Date.now()),
    );
    return () => {
      clearTimeout(timer);
    };
  }, [due]);
  const { auth } = credentials;
  const [said, setSaid] = useState<Words>();
  const { trouble, busy, note, start } = useTry(
    due === undefined || passed ? found : undefined,
    auth.state === "plugin" && auth.status.state === "running",
    said !== undefined,
  );
  // Where rows still come, a connection failed for one list, which says so itself.
  const says = trouble !== undefined && !(trouble.passes && holds === "live");
  const now = says && views.size > 0 ? { trouble, holds, since } : undefined;
  // A view that hides takes back what it told, and the line stands as it comes again.
  const changed =
    !(says && views.size === 0) && JSON.stringify(said) !== JSON.stringify(now);
  const wait = settlesIn(
    now !== undefined,
    isRefusal(said?.trouble.error?.code) &&
      since !== undefined &&
      holds !== "live",
  );
  const latest = useRef(now);
  useEffect(() => {
    latest.current = now;
  });
  useEffect(() => {
    if (!changed) return;
    const timer = setTimeout(() => {
      setSaid(latest.current);
    }, wait);
    return () => {
      clearTimeout(timer);
    };
  }, [changed, wait, said]);
  // From before it opens, so that the foot does not say it for that moment.
  const title = shown ? (said ?? now)?.trouble.title : undefined;
  useEffect(
    () => (title === undefined ? undefined : spaceStatus.lineShown(title)),
    [spaceStatus, title],
  );
  const stands = says || said !== undefined;
  const line = useMemo(() => ({ says: stands, tell }), [stands, tell]);
  return (
    <LineContext.Provider value={line}>
      <div className="flex h-full min-h-0 flex-col">
        {shown && said && (
          <Said {...said} busy={busy} note={note} onTry={start} />
        )}
        <div className="min-h-0 flex-1">{children}</div>
      </div>
    </LineContext.Provider>
  );
}

/**
 * A try of what failed: it shows that it asks until it is answered, and the
 * plugin's `running` it set off ends, and while the line `stands` with nothing
 * found, and then, where nothing changed, when it tried.
 */
function useTry(
  found: ClusterTrouble | undefined,
  running: boolean,
  stands: boolean,
) {
  const [tried, setTried] = useState<{
    readonly trouble: ClusterTrouble;
    readonly at?: string;
  }>();
  const asks = tried !== undefined && (tried.at === undefined || running);
  // A cluster that was reached since owes nothing to the try.
  if (tried && !asks && !found && !stands) setTried(undefined);
  const busy = asks || (tried !== undefined && !found);
  const unchanged =
    found !== undefined &&
    found.title === tried?.trouble.title &&
    found.error?.code === tried.trouble.error?.code;
  return {
    // While it asks, a run that has yet to fail leaves the line as it was.
    trouble: found ?? (asks ? tried.trouble : undefined),
    busy,
    note:
      unchanged && !busy && tried.at !== undefined
        ? `Tried at ${tried.at}, no change.`
        : undefined,
    /** `ask` tells whether the cluster takes requests again. */
    start: (ask: () => Promise<boolean>) => {
      if (!found) return;
      const trying = { trouble: found };
      setTried(trying);
      const shown = new Promise((resolve) => setTimeout(resolve, TRY_MS));
      void Promise.all([ask(), shown]).then(([takes]) => {
        const at = new Date().toLocaleTimeString("en-GB");
        setTried((last) =>
          last === trying ? (takes ? undefined : { ...trying, at }) : last,
        );
      });
    },
  };
}

function Said({
  trouble,
  holds,
  since,
  busy,
  note,
  onTry,
}: Words & {
  busy: boolean;
  note: string | undefined;
  onTry: (ask: () => Promise<boolean>) => void;
}) {
  const workbench = useWorkbench();
  const { backend, spaces, credentials } = workbench;
  const ref = useHandOnFocus<HTMLElement>();
  const id = useId();
  const title =
    holds === "kept" && since !== undefined
      ? `${trouble.brief} Nothing here is newer than ${clock(since)}.`
      : trouble.title;
  const run = (fix: Fix) => {
    switch (fix.kind) {
      case "tryAgain":
        onTry(() => {
          const { contexts } = spaces.active ?? { contexts: [] };
          return Promise.all(
            contexts.map((context) => backend.invoke("context_retry", context)),
          ).then(
            () => true,
            () => false,
          );
        });
        break;
      case "signIn":
        if (fix.label === "Try again")
          onTry(() => credentials.signIn().then(() => false));
        else void credentials.signIn();
        break;
      case "cancel":
        void credentials.cancel();
        break;
      case "review":
        credentials.setTrustOpen(true);
        break;
      case "open":
        workbench.openUrl(fix.value);
        break;
      case "copy":
        break;
    }
  };
  return (
    <section ref={ref} aria-labelledby={id} className="flex-none">
      <Banner
        wrap
        tone={trouble.running || holds !== "nothing" ? "warn" : "error"}
        icon={trouble.brief === SIGN_IN ? KeyRound : TriangleAlert}
        title={<span id={id}>{title}</span>}
        detail={
          (trouble.error ?? trouble.plugin) && (
            <div className="flex flex-wrap items-center gap-x-3">
              {trouble.error && (
                <Held>
                  <ErrorCode error={trouble.error} />
                </Held>
              )}
              {trouble.plugin && <Details plugin={trouble.plugin} />}
            </div>
          )
        }
        action={
          <div className="ml-auto flex flex-wrap items-center justify-end gap-2 py-1">
            <span role="status" className="text-support">
              {note}
            </span>
            {trouble.fixes.map((fix) =>
              fix.kind === "copy" ? (
                <CopyCommand
                  key={fix.kind}
                  label={fix.label}
                  command={fix.value}
                />
              ) : (
                <FixButton
                  key={fix.kind}
                  label={fix.label}
                  busy={busy && fix.label === "Try again"}
                  onClick={() => {
                    run(fix);
                  }}
                />
              ),
            )}
          </div>
        }
      >
        {trouble.words.length > 0
          ? trouble.words.map((word, index) => (
              <Fragment key={index}>
                <Piece word={word} />
              </Fragment>
            ))
          : undefined}
      </Banner>
    </section>
  );
}

function Piece({ word }: { word: Word }) {
  if (typeof word === "string") return word;
  return (
    <>
      <code className="font-mono select-text">
        {word.path ? (
          <CutInTheMiddle
            text={word.mono}
            floor={PATH_FLOOR}
            separator="/"
            inline
          />
        ) : (
          word.mono
        )}
      </code>
      {word.copy && <CopyCode text={word.mono} />}
    </>
  );
}

function CopyCode({ text }: { text: string }) {
  const ref = useHandOnFocus<HTMLSpanElement>();
  return (
    <span ref={ref} className="-my-1 ml-1 inline-flex align-middle">
      <CopyIcon text={text} label="Copy code" />
    </span>
  );
}

function FixButton({
  label,
  busy,
  onClick,
}: {
  label: string;
  busy: boolean;
  onClick: () => void;
}) {
  const ref = useHandOnFocus<HTMLButtonElement>();
  return (
    <Button
      ref={ref}
      size="sm"
      variant="outline"
      isLoading={busy}
      onClick={onClick}
    >
      {label}
    </Button>
  );
}

function CopyCommand({ label, command }: { label: string; command: string }) {
  const ref = useHandOnFocus<HTMLButtonElement>();
  const [result, copy] = useCopy(command);
  return (
    <Button ref={ref} size="sm" variant="outline" onClick={copy}>
      {result === "idle"
        ? label
        : result === "copied"
          ? "Copied"
          : "Could not copy"}
    </Button>
  );
}

/** The plugin's command, and while it runs or after it failed, what it printed. */
function Details({ plugin }: { plugin: ExecPlugin }) {
  const ref = useHandOnFocus<HTMLButtonElement>();
  const [open, setOpen] = useState(false);
  const returnFocus = useReturnFocus(open);
  const { credentials } = useWorkbench();
  useChanges(credentials.changes);
  const { auth } = credentials;
  const status =
    auth.state === "plugin" &&
    (auth.status.state === "running" || auth.status.state === "failed")
      ? auth.status
      : undefined;
  return (
    <Popover open={open} onOpenChange={setOpen}>
      <PopoverTrigger asChild>
        <button
          ref={ref}
          type="button"
          className="mt-1 rounded-sm text-xs text-support underline-offset-2 outline-none hover:text-content hover:underline focus-visible:shadow-[var(--focus-ring)]"
        >
          Details
        </button>
      </PopoverTrigger>
      <PopoverContent
        aria-label="Sign-in details"
        className="max-h-(--radix-popover-content-available-height) w-96 overflow-y-auto p-3"
        onCloseAutoFocus={returnFocus}
      >
        <SignInBody plugin={plugin} status={status} />
      </PopoverContent>
    </Popover>
  );
}

/** `21:58` of a moment, in local time, and `25 Dec, 21:58` of one before today. */
function clock(at: number): string {
  const today = new Date(at).toDateString() === new Date().toDateString();
  return new Date(at).toLocaleString("en-GB", {
    ...(!today && { day: "numeric", month: "short" }),
    hour: "2-digit",
    minute: "2-digit",
  });
}
