import type {
  ContextAuth,
  ExecPlugin,
  ExecReview,
  PluginStatus,
} from "@twigo/protocol";
import { wire, type FakeBackend } from "@twigo/protocol/testing";

export const AZURE: ExecPlugin = {
  command: "kubelogin",
  args: [
    "get-token",
    "--login",
    "devicecode",
    "--server-id",
    "6dae42f8-4368-4678-94ff-3960e28e3630",
    "--client-id",
    "80faf920-1908-4b52-b5ef-a8e7bedfc67a",
    "--tenant-id",
    "4c3e5b0a-7f1d-4e8a-9b6c-2d1f0e9a8b7c",
    "--environment",
    "AzurePublicCloud",
  ],
  env: [],
  digest: "azure-prod-eu",
  signsIn: true,
};

export const OIDC: ExecPlugin = {
  command: "kubectl",
  args: [
    "oidc-login",
    "get-token",
    "--oidc-issuer-url=https://dex.staging.example.com",
    "--oidc-client-id=twigo",
  ],
  env: [],
  digest: "oidc-staging",
  signsIn: true,
};

export const AWS: ExecPlugin = {
  command: "aws",
  args: [
    "--region",
    "eu-west-1",
    "eks",
    "get-token",
    "--cluster-name",
    "dev",
    "--output",
    "json",
  ],
  env: [{ name: "AWS_PROFILE", value: "dev-admin" }],
  digest: "aws-dev",
  signsIn: false,
};

export const TSH: ExecPlugin = {
  command: "/usr/local/bin/tsh",
  args: [
    "kube",
    "credentials",
    "--kube-cluster=qa",
    "--teleport-cluster=teleport.example.com",
    "--proxy=teleport.example.com:443",
  ],
  env: [],
  digest: "tsh-qa",
  signsIn: true,
};

/** What kubelogin prints while it waits for the person, as Rancher's copy of the Entra device-code line reads (rancher v2.15.3). */
export const DEVICE_CODE =
  "To sign in, use a web browser to open the page https://microsoft.com/devicelogin and enter the code F3JQ7K9PL to authenticate.\n";

/** What aws-cli 2.39.3 prints when the SSO session has expired, exit code 255. */
const AWS_SSO_EXPIRED =
  "\naws: [ERROR]: The SSO session associated with this profile has expired or is otherwise invalid. To refresh this SSO session run aws sso login with the corresponding profile.\n";

export const ready = (): PluginStatus => ({
  state: "ready",
  expires: new Date(Date.now() + 3_600_000).toISOString(),
});

export const running = (
  output = "",
  since = new Date().toISOString(),
): PluginStatus => ({ state: "running", since, output });

export const exited: PluginStatus = {
  state: "failed",
  error: wire(
    "credentials.plugin-failed",
    "exec: executable aws failed with exit code 255",
  ),
  output: AWS_SSO_EXPIRED,
  installHint: null,
};

export const cancelled = (plugin: ExecPlugin, output = ""): PluginStatus => ({
  state: "failed",
  error: wire(
    "credentials.plugin-cancelled",
    `exec: ${plugin.command} was cancelled`,
  ),
  output,
  installHint: null,
});

export const using = (
  plugin: ExecPlugin,
  status: PluginStatus,
): ContextAuth => ({
  state: "plugin",
  plugin,
  status,
});

export const untrusted = (plugin: ExecPlugin): ContextAuth => ({
  state: "untrusted",
  plugin,
});

/** The credentials the contexts of a catalog start with: a plugin each that is trusted and has a credential. */
export function trusted(): Record<string, ContextAuth> {
  return {
    "prod-eu": using(AZURE, ready()),
    staging: using(OIDC, ready()),
    dev: using(AWS, ready()),
    qa: using(TSH, ready()),
  };
}

/**
 * Scripts what the watch of each context's credentials answers, and returns
 * what the core does when a context's credentials change: it sends the new
 * state down the watch, and a watch opened later is answered with it.
 */
export function credentialed(
  fake: FakeBackend,
  auths: Record<string, ContextAuth> = trusted(),
): (context: string, auth: ContextAuth) => void {
  fake.reply(
    "context_auth_watch",
    (context) => auths[context] ?? { state: "none" },
  );
  return (context, auth) => {
    auths[context] = auth;
    fake
      .stream("context_auth_watch", (watched) => watched === context)
      .push(auth);
  };
}

/** The first start's review, listing the plugins of `auths` that nobody trusted. */
export function review(
  fake: FakeBackend,
  auths: Record<string, ContextAuth>,
): void {
  const plugins = new Map<string, ExecReview["plugins"][number]>();
  for (const [context, auth] of Object.entries(auths)) {
    if (auth.state !== "untrusted") continue;
    const listed = plugins.get(auth.plugin.digest);
    if (listed) listed.contexts.push(context);
    else
      plugins.set(auth.plugin.digest, {
        plugin: auth.plugin,
        contexts: [context],
      });
  }
  fake.reply("exec_review", {
    reviewed: false,
    plugins: [...plugins.values()],
  });
}
