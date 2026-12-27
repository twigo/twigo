import { useState } from "react";
import { ShieldAlert } from "lucide-react";
import type { DeniedPlugin, ExecPlugin, ReviewedPlugin } from "@twigo/protocol";
import {
  Button,
  Dialog,
  DialogContent,
  DialogDescription,
  DialogFooter,
  DialogTitle,
} from "@twigo/ui";
import { useChanges, useReturnFocus, useWorkbench } from "../../react";

/**
 * Asks before the active context's plugin first runs, or runs changed
 * (ARCHITECTURE 6.2): a plugin is a command chosen by whoever wrote the
 * kubeconfig.
 */
export function TrustDialog() {
  const { credentials } = useWorkbench();
  useChanges(credentials.changes);
  const { prompt, context } = credentials;
  const returnFocus = useReturnFocus(
    prompt !== undefined && context !== undefined,
  );
  if (!prompt || context === undefined) return null;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        credentials.setTrustOpen(open);
      }}
    >
      <DialogContent className="max-w-lg p-4" onCloseAutoFocus={returnFocus}>
        <div className="flex items-start gap-2.5">
          <ShieldAlert
            aria-hidden
            className="mt-0.5 size-4 shrink-0 text-warn-foreground"
          />
          <div className="min-w-0 flex-1">
            <DialogTitle className="text-body font-semibold">
              Run this command for {context}?
            </DialogTitle>
            <DialogDescription className="mt-1 text-xs text-support">
              Your kubeconfig gets this cluster's credentials from a program.
              Twigo runs it only if you trust it, and asks again if it changes.
            </DialogDescription>
          </div>
        </div>
        <Command plugin={prompt} />
        <DialogFooter>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              credentials.setTrustOpen(false);
            }}
          >
            Not now
          </Button>
          <Button
            size="sm"
            onClick={() => {
              void credentials.trust(prompt.digest);
            }}
          >
            Trust and connect
          </Button>
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

/**
 * The first start's list of every plugin the kubeconfigs name, with those
 * kuberc denies apart, which nobody can trust.
 */
export function ReviewDialog() {
  const { credentials } = useWorkbench();
  useChanges(credentials.changes);
  const { review, denied } = credentials;
  const [kept, setKept] = useState<ReadonlySet<string> | undefined>();
  const open = review.length > 0 || denied.length > 0;
  const returnFocus = useReturnFocus(open);
  if (!open) return null;
  const chosen = kept ?? new Set(review.map((p) => p.plugin.digest));
  const toggle = (digest: string) => {
    const next = new Set(chosen);
    if (next.has(digest)) next.delete(digest);
    else next.add(digest);
    setKept(next);
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) void credentials.answerReview([]);
      }}
    >
      <DialogContent className="max-w-xl p-4" onCloseAutoFocus={returnFocus}>
        <div className="flex items-start gap-2.5">
          <ShieldAlert
            aria-hidden
            className="mt-0.5 size-4 shrink-0 text-warn-foreground"
          />
          <div className="min-w-0 flex-1">
            <DialogTitle className="text-body font-semibold">
              Trust the credential programs in your kubeconfig?
            </DialogTitle>
            <DialogDescription className="mt-1 text-xs text-support">
              These clusters get their credentials from programs your kubeconfig
              names. Twigo runs one only if you trust it; any you leave out ask
              when you open their cluster.
            </DialogDescription>
          </div>
        </div>
        <ul className="mt-3 max-h-80 space-y-2 overflow-auto">
          {denied.map((plugin) => (
            <Denied key={deniedKey(plugin)} plugin={plugin} />
          ))}
          {review.map(({ plugin, contexts }: ReviewedPlugin) => (
            <li key={plugin.digest}>
              <label className="flex cursor-pointer items-start gap-2">
                <input
                  type="checkbox"
                  className="mt-2.5 accent-brand-fill"
                  checked={chosen.has(plugin.digest)}
                  onChange={() => {
                    toggle(plugin.digest);
                  }}
                />
                <div className="min-w-0 flex-1">
                  <Command plugin={plugin} />
                  <p className="mt-1 text-2xs text-support">
                    {contexts.join(", ")}
                  </p>
                </div>
              </label>
            </li>
          ))}
        </ul>
        <DialogFooter>
          <Button
            size="sm"
            variant="ghost"
            onClick={() => {
              void credentials.answerReview([]);
            }}
          >
            {review.length > 0 ? "Ask me later" : "Close"}
          </Button>
          {review.length > 0 && (
            <Button
              size="sm"
              disabled={chosen.size === 0}
              onClick={() => {
                void credentials.answerReview([...chosen]);
              }}
            >
              Trust {chosen.size === review.length ? "all" : "selected"}
            </Button>
          )}
        </DialogFooter>
      </DialogContent>
    </Dialog>
  );
}

function deniedKey({ command, args, error }: DeniedPlugin): string {
  return JSON.stringify([command, args, error.message]);
}

/** A plugin kuberc denies: its command line and kuberc's reason, with nothing to choose. */
function Denied({ plugin }: { plugin: DeniedPlugin }) {
  return (
    <li>
      <div className="mt-3 rounded-lg border border-border bg-muted p-2 font-mono text-2xs leading-[18px]">
        <p className="break-all">
          <span className="font-semibold">{plugin.command}</span>{" "}
          {plugin.args.join(" ")}
        </p>
      </div>
      <p className="mt-1 text-2xs text-support">{plugin.contexts.join(", ")}</p>
      <p className="mt-1 text-2xs text-warn-foreground">
        Your kuberc does not let it run: {plugin.error.message}
      </p>
    </li>
  );
}

function Command({ plugin }: { plugin: ExecPlugin }) {
  return (
    <div className="mt-3 rounded-lg border border-border bg-muted p-2 font-mono text-2xs leading-[18px]">
      <p className="break-all">
        <span className="font-semibold">{plugin.command}</span>{" "}
        {plugin.args.join(" ")}
      </p>
      {plugin.program !== plugin.command && (
        <p className="break-all text-support">runs {plugin.program}</p>
      )}
      {plugin.env.length > 0 && (
        <ul className="mt-1 text-support">
          {plugin.env.map(({ name, value }) => (
            <li key={name} className="break-all">
              {name}={value}
            </li>
          ))}
        </ul>
      )}
    </div>
  );
}
