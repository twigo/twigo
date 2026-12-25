import { KeyRound, Loader2, ShieldAlert, TriangleAlert } from "lucide-react";
import { programName } from "../../cluster/trouble";
import type { Workbench } from "../../services";
import type { Wait } from "../../waits/service";

/**
 * The active context's credentials, when they need the person: a plugin to
 * install or to trust, one kuberc denies, a run under way, or one that failed.
 * The line over the cluster's views says it, so this waits only while no line
 * is on screen, and its action opens the cluster's home, which has one.
 */
export function registerCredentialWaits({
  waits,
  credentials,
  spaceStatus,
  spaces,
  editors,
}: Workbench): void {
  waits.register({
    order: 100,
    changes: [credentials.changes, spaceStatus.changes],
    waits: () => {
      const wait =
        spaceStatus.line === undefined ? waitOf(credentials) : undefined;
      if (!wait) return [];
      const home = spaces.active && editors.permanentOf(spaces.active.id);
      return [
        {
          id: "credentials",
          ...wait,
          ...(home !== undefined && {
            action: {
              label: "Show",
              run: () => {
                editors.open(home);
              },
            },
          }),
        },
      ];
    },
  });
}

function waitOf(
  credentials: Workbench["credentials"],
): Omit<Wait, "id"> | undefined {
  const { auth } = credentials;
  switch (auth.state) {
    case "invalid":
      return refused("Kubeconfig entry unusable");
    case "missing":
      return refused(`${auth.command} not found`);
    case "denied":
      return {
        ...refused(`${programName(auth.command)} denied by kuberc`),
        icon: ShieldAlert,
      };
    case "untrusted":
      return {
        text: `Trust ${programName(auth.plugin.command)}?`,
        icon: ShieldAlert,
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
            : `Running ${programName(plugin.command)}…`,
        icon: failed ? TriangleAlert : Loader2,
        spin: !failed,
      };
    }
    case "none":
      return undefined;
  }
}

const refused = (text: string): Omit<Wait, "id"> => ({
  text,
  icon: TriangleAlert,
});
