import type {
  Context,
  ContextAuth,
  ErrorCode,
  ExecPlugin,
  PluginStatus,
} from "@twigo/protocol";
import type { ErrorLike } from "../errors";
import { hints, remedy } from "../parts/credentials/output";

/** A piece of the line's sentence: words, or a value in monospace, such as a path, which is cut in the middle where it is long. */
export type Word =
  | string
  | {
      readonly mono: string;
      readonly path?: boolean;
      /** It has a button that copies it beside it. */
      readonly copy?: boolean;
    };

/** A button of the line: what it does, and the page it opens or the command it copies. */
export type Fix =
  | {
      readonly kind: "signIn" | "tryAgain" | "cancel" | "review";
      readonly label: string;
    }
  | {
      readonly kind: "open" | "copy";
      readonly label: string;
      readonly value: string;
    };

/**
 * What keeps every request from a cluster, in words, and what to do about it
 * (ARCHITECTURE 6.2).
 */
export interface ClusterTrouble {
  /** Why, over a view that has read nothing. */
  readonly title: string;
  /** What starts the title over rows that stay, before how old they are. */
  readonly brief: string;
  readonly words: readonly Word[];
  readonly fixes: readonly Fix[];
  /** The failure whose code and details stand under the words. */
  readonly error?: ErrorLike;
  /** A connection that failed may come back by itself, so over rows that stay it is said only once it has lasted. */
  readonly passes?: boolean;
  /** A sign-in runs. */
  readonly running?: boolean;
  /** The plugin whose command and run Details shows. */
  readonly plugin?: ExecPlugin;
}

export interface ClusterFacts {
  /** The credentials of the cluster's one context; undefined until Rust has told them. */
  readonly auth: ContextAuth | undefined;
  /** The run of a plugin under way needs the person. */
  readonly asking: boolean;
  readonly context: Context | undefined;
  /** What the connection to the cluster failed with. */
  readonly failure: ErrorLike | undefined;
}

/** The families of what keeps every request from its cluster, besides a refused credential. */
const FAMILIES: ReadonlySet<string> = new Set([
  "connect",
  "credentials",
  "kubeconfig",
  "context",
  "kuberc",
]);

/** What a run of a plugin that gave no credential ends in. */
const RUN_FAILED: ReadonlySet<string> = new Set([
  "credentials.plugin-cancelled",
  "credentials.plugin-failed",
  "credentials.plugin-timeout",
]);

const familyOf = (code: string) => code.slice(0, code.indexOf("."));

/** Whether a failure keeps every request from its cluster, so that one line says it over each view of the cluster. */
export function isClusterFailure(code: string): boolean {
  return code === "server.unauthorized" || FAMILIES.has(familyOf(code));
}

/** Whether a failure is of the credentials, which a try of others takes back before the cluster answers it. */
export function isRefusal(code: string | undefined): boolean {
  return (
    code === "server.unauthorized" ||
    (code !== undefined && familyOf(code) === "credentials")
  );
}

export const programName = (command: string): string =>
  command.split("/").pop() ?? command;

export const SIGN_IN = "Not signed in.";
const UNREACHED = "The cluster does not answer.";
const UNUSABLE = "This context cannot be used.";

const TRY: Fix = { kind: "tryAgain", label: "Try again" };

/** Running the plugin: signing in, or only asking it again where it signs nobody in. */
const run = (plugin: ExecPlugin, elsewhere = false): Fix => ({
  kind: "signIn",
  label: plugin.signsIn && !elsewhere ? "Sign in" : "Try again",
});

/** What the code says of a connection that failed, around the server it did not reach. */
const CONNECT: Partial<Record<ErrorCode, readonly [string, string]>> = {
  "connect.refused": ["Nothing listens at ", ": the VPN or tunnel may be off."],
  "connect.unresolved": ["The name of ", " does not resolve."],
  "connect.timeout": ["No answer came from ", " in time."],
  "connect.tls": ["The TLS handshake with ", " failed."],
  "connect.proxy": ["The proxy on the way to ", " failed."],
  "connect.lost": ["The connection to ", " was lost."],
};

const OTHER = ["Twigo cannot reach ", "."] as const;

function unusable(error: ErrorLike, canTry: boolean): ClusterTrouble {
  return {
    title: UNUSABLE,
    brief: UNUSABLE,
    words: [error.message],
    fixes: canTry ? [TRY] : [],
    error,
  };
}

function unfinished(
  plugin: ExecPlugin,
  status: Extract<PluginStatus, { state: "failed" }>,
): ClusterTrouble {
  const name = programName(plugin.command);
  const fix = remedy(status.output, plugin);
  return {
    title: plugin.signsIn
      ? "The sign-in did not finish."
      : `${name} gave no credentials.`,
    brief: SIGN_IN,
    words: fix
      ? ["Run ", { mono: fix }, " in a terminal, then try again."]
      : [
          { mono: name },
          status.error.code === "credentials.plugin-cancelled"
            ? " was stopped before it gave a credential."
            : " stopped with an error.",
        ],
    fixes: [
      ...(fix
        ? [{ kind: "copy", label: "Copy command", value: fix } as const]
        : []),
      run(plugin, fix !== undefined),
    ],
    error: status.error,
    plugin,
  };
}

function asked(plugin: ExecPlugin, output: string): ClusterTrouble {
  const { url, code } = hints(output);
  return {
    title: "Finish signing in in your browser.",
    brief: SIGN_IN,
    words: code
      ? ["Enter the code ", { mono: code, copy: true }, " on the sign-in page."]
      : url
        ? ["If no browser opened, open the sign-in page."]
        : [],
    fixes: [
      ...(url
        ? [
            {
              kind: "open",
              label: "Open the sign-in page",
              value: url,
            } as const,
          ]
        : []),
      { kind: "cancel", label: "Cancel" },
    ],
    running: true,
    plugin,
  };
}

function silent(plugin: ExecPlugin): ClusterTrouble {
  return {
    title: `${programName(plugin.command)} has not answered yet.`,
    brief: SIGN_IN,
    words: ["Twigo connects once it gives credentials."],
    fixes: [{ kind: "cancel", label: "Cancel" }],
    running: true,
    plugin,
  };
}

function refused(
  auth: ContextAuth,
  context: Context | undefined,
  error: ErrorLike,
): ClusterTrouble {
  if (auth.state === "plugin") {
    const { plugin } = auth;
    return {
      title: `The cluster does not accept what ${programName(plugin.command)} gave.`,
      brief: SIGN_IN,
      words: ["You may be signed in to another account."],
      fixes: [run(plugin)],
      error,
      plugin,
    };
  }
  return {
    title: "The cluster does not accept your credentials.",
    brief: SIGN_IN,
    words: [
      "Put a new token or certificate in ",
      fileOf(context),
      " and Twigo connects by itself.",
    ],
    fixes: [TRY],
    error,
  };
}

const fileOf = (context: Context | undefined): Word =>
  context ? { mono: context.source, path: true } : "the kubeconfig";

function unreached(
  context: Context | undefined,
  error: ErrorLike,
): ClusterTrouble {
  const common = { brief: UNREACHED, fixes: [TRY], error, passes: true };
  if (error.code === "connect.certificate") {
    const title = "The cluster's certificate is not trusted.";
    return {
      ...common,
      title,
      brief: title,
      words: ["The authority in ", fileOf(context), " did not sign it."],
    };
  }
  const host = context?.server?.replace(/^[a-z][a-z0-9+.-]*:\/\//i, "");
  const [before, after] = CONNECT[error.code] ?? OTHER;
  return {
    ...common,
    title: UNREACHED,
    words: [before, host ? { mono: host } : "the server", after],
  };
}

/**
 * The one thing to say of a cluster that no request reaches, or none: what its
 * context's credentials need of the person comes first, then what its
 * connection failed with.
 */
export function troubleOf({
  auth,
  asking,
  context,
  failure,
}: ClusterFacts): ClusterTrouble | undefined {
  switch (auth?.state) {
    case "invalid":
    case "denied":
      return unusable(auth.error, false);
    case "missing": {
      const hint = auth.installHint?.trim().split("\n")[0];
      const title = `${programName(auth.command)} is not installed.`;
      return {
        title,
        brief: title,
        words: hint ? [hint] : [],
        fixes: [TRY],
        error: auth.error,
      };
    }
    case "untrusted":
      return {
        title: `Let ${programName(auth.plugin.command)} sign you in?`,
        brief: SIGN_IN,
        words: [
          "Twigo has not run ",
          { mono: programName(auth.plugin.command) },
          " yet.",
        ],
        fixes: [{ kind: "review", label: "Review…" }],
        plugin: auth.plugin,
      };
    case "plugin": {
      const { plugin, status } = auth;
      if (status.state === "failed") return unfinished(plugin, status);
      if (status.state === "running" && asking) {
        return plugin.signsIn ? asked(plugin, status.output) : silent(plugin);
      }
      // What the run before met is not yet what this one does.
      if (
        failure &&
        ((status.state === "running" &&
          familyOf(failure.code) === "credentials") ||
          (status.state === "ready" && RUN_FAILED.has(failure.code)))
      )
        return undefined;
      break;
    }
    case "none":
    case undefined:
      break;
  }
  if (!failure || !isClusterFailure(failure.code)) return undefined;
  if (failure.code === "server.unauthorized") {
    return auth && refused(auth, context, failure);
  }
  if (familyOf(failure.code) === "connect") {
    return unreached(context, failure);
  }
  return unusable(
    failure,
    familyOf(failure.code) === "credentials" &&
      failure.code !== "credentials.plugin-denied",
  );
}
