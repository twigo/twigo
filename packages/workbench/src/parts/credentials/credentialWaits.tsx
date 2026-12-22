import { KeyRound, Loader2, ShieldAlert, TriangleAlert } from "lucide-react";
import type { ErrorLike } from "../../errors";
import { ErrorMessage } from "../../ErrorMessage";
import type { Workbench } from "../../services";
import type { Wait } from "../../waits/service";

/**
 * The active context's credentials, when they need the person: a plugin to
 * install or to trust, one kuberc denies, a run under way, or one that failed,
 * whose panel its action shows and hides ({@link SignInPanel}).
 */
export function registerCredentialWaits({
  waits,
  credentials,
}: Workbench): void {
  waits.register({
    order: 100,
    changes: [credentials.changes],
    waits: () => {
      const wait = waitOf(credentials);
      return wait ? [{ id: "credentials", ...wait }] : [];
    },
  });
}

function waitOf(
  credentials: Workbench["credentials"],
): Omit<Wait, "id"> | undefined {
  const { auth, panelOpen } = credentials;
  switch (auth.state) {
    case "invalid":
      return refused("Kubeconfig entry unusable", auth.error);
    case "missing":
      return refused(`${auth.command} not found`, auth.error, auth.installHint);
    case "denied":
      return {
        ...refused(`${base(auth.command)} denied by kuberc`, auth.error),
        icon: ShieldAlert,
      };
    case "untrusted":
      return {
        text: `Trust ${base(auth.plugin.command)}?`,
        icon: ShieldAlert,
        action: {
          label: "Review…",
          run: () => {
            credentials.setTrustOpen(true);
          },
        },
      };
    case "plugin": {
      const { plugin, status } = auth;
      if (status.state === "waiting") {
        return { text: "Sign-in waits for this window", icon: KeyRound };
      }
      if (status.state !== "running" && status.state !== "failed") {
        return undefined;
      }
      const failed = status.state === "failed";
      return {
        text: failed
          ? plugin.signsIn
            ? "Sign-in failed"
            : "No credentials"
          : plugin.signsIn
            ? "Signing in…"
            : `Running ${base(plugin.command)}…`,
        icon: failed ? TriangleAlert : Loader2,
        spin: !failed,
        action: {
          label: panelOpen ? "Hide" : "Show",
          expanded: panelOpen,
          run: () => {
            credentials.setPanelOpen(!credentials.panelOpen);
          },
        },
      };
    }
    case "none":
      return undefined;
  }
}

function refused(
  text: string,
  error: ErrorLike,
  hint?: string | null,
): Omit<Wait, "id"> {
  return {
    text,
    icon: TriangleAlert,
    content: (
      <div className="grid gap-1 wrap-anywhere">
        <p className="text-body font-semibold text-content">{text}</p>
        <div className="text-support">
          <ErrorMessage error={error} />
        </div>
        {hint && <p className="whitespace-pre-line text-support">{hint}</p>}
      </div>
    ),
  };
}

function base(command: string): string {
  return command.split("/").pop() ?? command;
}
