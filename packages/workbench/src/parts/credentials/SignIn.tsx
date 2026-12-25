import { useEffect, useState } from "react";
import { Check, Copy, ExternalLink } from "lucide-react";
import type { ExecPlugin, PluginStatus } from "@twigo/protocol";
import { Button, LinkButton } from "@twigo/ui";
import { useWorkbench } from "../../react";
import { hints, plain } from "./output";

/** A run of a plugin that has something to show: under way, or failed. */
export type Shown = Extract<
  PluginStatus,
  { state: "running" } | { state: "failed" }
>;

/**
 * What Details shows of a context's plugin: its command, and of its run the
 * link, why it failed, what it printed and how long it has run.
 */
export function SignInBody({
  plugin,
  status,
}: {
  plugin: ExecPlugin;
  status?: Shown | undefined;
}) {
  const output = status ? plain(status.output).trim() : "";
  const url =
    status?.state === "running" ? hints(status.output).url : undefined;
  return (
    <div className="space-y-2 text-xs">
      <p className="font-mono text-2xs break-all text-support select-text">
        {[plugin.command, ...plugin.args].join(" ")}
      </p>
      {status?.state === "failed" && (
        <>
          <p className="wrap-anywhere text-error">{status.error.message}</p>
          {status.installHint && (
            <p className="whitespace-pre-wrap text-support">
              {status.installHint}
            </p>
          )}
        </>
      )}
      {url && <Link url={url} />}
      {status && output !== "" && (
        <Output
          key={status.state}
          text={output}
          open={status.state === "failed"}
        />
      )}
      {status?.state === "running" && (
        <p className="text-support tabular-nums">
          <Elapsed since={status.since} />
        </p>
      )}
    </div>
  );
}

/** A button, not an anchor: a link the webview could follow would put the sign-in page in Twigo's own window. */
function Link({ url }: { url: string }) {
  const workbench = useWorkbench();
  return (
    <div className="flex items-center gap-1">
      <LinkButton
        className="min-w-0 truncate font-mono text-2xs"
        title={`Open ${url}`}
        onClick={() => {
          workbench.openUrl(url);
        }}
      >
        {url}
      </LinkButton>
      <ExternalLink aria-hidden className="size-3 shrink-0 text-support" />
      <CopyIcon text={url} label="Copy link" />
    </div>
  );
}

/** A copy icon that is always in sight and in the tab order, unlike a row's `CopyButton`. */
export function CopyIcon({ text, label }: { text: string; label: string }) {
  const workbench = useWorkbench();
  const [copied, setCopied] = useState(false);
  return (
    <Button
      size="icon-sm"
      variant="ghost"
      aria-label={label}
      title={label}
      onClick={() => {
        navigator.clipboard.writeText(text).then(
          () => {
            setCopied(true);
            setTimeout(() => {
              setCopied(false);
            }, 1500);
          },
          (error: unknown) => {
            workbench.report(error);
          },
        );
      }}
    >
      {copied ? <Check /> : <Copy />}
    </Button>
  );
}

function Output({ text, open }: { text: string; open: boolean }) {
  const [shown, setShown] = useState(open);
  return (
    <div>
      <button
        type="button"
        className="rounded-sm text-support underline-offset-2 outline-none hover:underline focus-visible:shadow-[var(--focus-ring)]"
        onClick={() => {
          setShown(!shown);
        }}
      >
        {shown ? "Hide output" : "Show output"}
      </button>
      {shown && (
        <pre className="mt-1.5 max-h-40 overflow-auto whitespace-pre-wrap rounded-lg border border-border bg-muted p-2 font-mono text-2xs">
          {text}
        </pre>
      )}
    </div>
  );
}

function Elapsed({ since }: { since: string }) {
  const started = Date.parse(since);
  const [now, setNow] = useState(started);
  useEffect(() => {
    const tick = () => {
      setNow(Date.now());
    };
    tick();
    const timer = setInterval(tick, 1000);
    return () => {
      clearInterval(timer);
    };
  }, []);
  const seconds = Math.max(0, Math.floor((now - started) / 1000));
  return (
    <>
      {Math.floor(seconds / 60)}:{String(seconds % 60).padStart(2, "0")}
    </>
  );
}
