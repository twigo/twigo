import { expect, test } from "vitest";
import type { Context, ContextAuth, ErrorCode } from "@twigo/protocol";
import { context, wire } from "@twigo/protocol/testing";
import {
  AWS,
  AZURE,
  cancelled,
  DEVICE_CODE,
  exited,
  OIDC,
  ready,
  running,
  untrusted,
  using,
} from "../credentials.fake";
import { isClusterFailure, troubleOf, type ClusterFacts } from "./trouble";

const PROD: Context = context("prod-eu");

const NONE: ContextAuth = { state: "none" };

const failed = (code: ErrorCode, message = "the message") =>
  wire(code, message);

function said(facts: Partial<ClusterFacts>) {
  const trouble = troubleOf({
    auth: NONE,
    asking: false,
    context: PROD,
    failure: undefined,
    ...facts,
  });
  return (
    trouble && {
      title: trouble.title,
      words: trouble.words
        .map((word) => (typeof word === "string" ? word : word.mono))
        .join(""),
      actions: trouble.fixes.map(({ label }) => label),
    }
  );
}

const REFUSED = failed("server.unauthorized");

test.each<[string, Partial<ClusterFacts>, string, string, string[]]>([
  [
    "a refusal with no plugin",
    { failure: REFUSED },
    "The cluster does not accept your credentials.",
    "Put a new token or certificate in ~/.kube/config and Twigo connects by itself.",
    ["Try again"],
  ],
  [
    "a refusal of what a plugin that signs in gave",
    { auth: using(AZURE, ready()), failure: REFUSED },
    "The cluster does not accept what kubelogin gave.",
    "You may be signed in to another account.",
    ["Sign in"],
  ],
  [
    "a refusal of what a plugin that signs nobody in gave",
    { auth: using(AWS, ready()), failure: REFUSED },
    "The cluster does not accept what aws gave.",
    "You may be signed in to another account.",
    ["Try again"],
  ],
  [
    "a sign-in that failed",
    { auth: using(OIDC, cancelled(OIDC)) },
    "The sign-in did not finish.",
    "kubectl was stopped before it gave a credential.",
    ["Sign in"],
  ],
  [
    "a plugin that gave nothing, and said how to mend it",
    { auth: using(AWS, exited), failure: failed("credentials.plugin-failed") },
    "aws gave no credentials.",
    "Run aws sso login --profile dev-admin in a terminal, then try again.",
    ["Copy command", "Try again"],
  ],
  [
    "a sign-in that takes a terminal",
    {
      auth: using(OIDC, {
        state: "failed",
        error: wire("credentials.plugin-failed", "exit code 4"),
        output: "Run kubectl auth login, then try again.",
        installHint: null,
      }),
    },
    "The sign-in did not finish.",
    "Run kubectl auth login in a terminal, then try again.",
    ["Copy command", "Try again"],
  ],
  [
    "a run that needs the person and printed a code",
    { auth: using(AZURE, running(DEVICE_CODE)), asking: true },
    "Finish signing in in your browser.",
    "Enter the code F3JQ7K9PL on the sign-in page.",
    ["Open the sign-in page", "Cancel"],
  ],
  [
    "a run that needs the person and printed a link",
    {
      auth: using(OIDC, running("Open http://localhost:8000/ to sign in")),
      asking: true,
    },
    "Finish signing in in your browser.",
    "If no browser opened, open the sign-in page.",
    ["Open the sign-in page", "Cancel"],
  ],
  [
    "a run that needs the person and printed nothing",
    { auth: using(OIDC, running()), asking: true },
    "Finish signing in in your browser.",
    "",
    ["Cancel"],
  ],
  [
    "a long run of a plugin that signs nobody in",
    { auth: using(AWS, running()), asking: true },
    "aws has not answered yet.",
    "Twigo connects once it gives credentials.",
    ["Cancel"],
  ],
  [
    "a plugin nobody trusts yet",
    { auth: untrusted(AZURE) },
    "Let kubelogin sign you in?",
    "Twigo has not run kubelogin yet.",
    ["Review…"],
  ],
  [
    "a plugin that is not installed",
    {
      auth: {
        state: "missing",
        command: "/usr/local/bin/aws",
        error: failed("credentials.plugin-missing"),
        installHint: "brew install awscli\nThen run aws configure.\n",
      },
    },
    "aws is not installed.",
    "brew install awscli",
    ["Try again"],
  ],
  [
    "a plugin kuberc denies",
    {
      auth: {
        state: "denied",
        command: "aws",
        error: failed("credentials.plugin-denied", "kuberc denies aws"),
      },
    },
    "This context cannot be used.",
    "kuberc denies aws",
    [],
  ],
  [
    "a kubeconfig entry that cannot be used",
    {
      auth: {
        state: "invalid",
        error: failed("context.missing-user", "no user ops"),
      },
    },
    "This context cannot be used.",
    "no user ops",
    [],
  ],
  [
    "a kubeconfig that cannot be read",
    { failure: failed("kubeconfig.unreadable", "cannot read it") },
    "This context cannot be used.",
    "cannot read it",
    [],
  ],
  [
    "a credential that a try may get",
    { failure: failed("credentials.oidc-refresh", "the issuer is down") },
    "This context cannot be used.",
    "the issuer is down",
    ["Try again"],
  ],
  [
    "a certificate nobody signed",
    { failure: failed("connect.certificate") },
    "The cluster's certificate is not trusted.",
    "The authority in ~/.kube/config did not sign it.",
    ["Try again"],
  ],
  [
    "a refused connection",
    { failure: failed("connect.refused") },
    "The cluster does not answer.",
    "Nothing listens at prod-eu.example:6443: the VPN or tunnel may be off.",
    ["Try again"],
  ],
  [
    "a name that does not resolve",
    { failure: failed("connect.unresolved") },
    "The cluster does not answer.",
    "The name of prod-eu.example:6443 does not resolve.",
    ["Try again"],
  ],
  [
    "no answer in time",
    { failure: failed("connect.timeout") },
    "The cluster does not answer.",
    "No answer came from prod-eu.example:6443 in time.",
    ["Try again"],
  ],
  [
    "a failed handshake",
    { failure: failed("connect.tls") },
    "The cluster does not answer.",
    "The TLS handshake with prod-eu.example:6443 failed.",
    ["Try again"],
  ],
  [
    "a failed proxy",
    { failure: failed("connect.proxy") },
    "The cluster does not answer.",
    "The proxy on the way to prod-eu.example:6443 failed.",
    ["Try again"],
  ],
  [
    "a lost connection",
    { failure: failed("connect.lost") },
    "The cluster does not answer.",
    "The connection to prod-eu.example:6443 was lost.",
    ["Try again"],
  ],
  [
    "a connection that fails otherwise",
    { failure: failed("connect.other"), context: undefined },
    "The cluster does not answer.",
    "Twigo cannot reach the server.",
    ["Try again"],
  ],
])("%s", (_, facts, title, words, actions) => {
  expect(said(facts)).toEqual({ title, words, actions });
});

test.each<[string, Partial<ClusterFacts>]>([
  ["a cluster that is reached", {}],
  ["an answer that refuses one kind", { failure: failed("server.forbidden") }],
  ["a failure that one API has", { failure: failed("server.unavailable") }],
  [
    "a silent run of a plugin that signs in",
    { auth: using(AZURE, running()), asking: false },
  ],
  [
    "a run of a plugin that signs nobody in that has yet to run long",
    { auth: using(AWS, running()), asking: false },
  ],
  [
    "the failure of a run before the one that gave a credential",
    {
      auth: using(AWS, ready()),
      failure: failed("credentials.plugin-failed"),
    },
  ],
  [
    "a refusal before the context's credentials are known",
    { auth: undefined, failure: REFUSED },
  ],
])("%s says nothing", (_, facts) => {
  expect(said(facts)).toBeUndefined();
});

test("a failure that keeps every request from its cluster is one of its families, or a refused credential", () => {
  expect(
    [
      "connect.refused",
      "credentials.plugin-failed",
      "kubeconfig.unreadable",
      "context.invalid",
      "kuberc.unreadable",
      "server.unauthorized",
    ].every(isClusterFailure),
  ).toBe(true);
  expect(
    ["server.forbidden", "server.unavailable", "link.refused"].some(
      isClusterFailure,
    ),
  ).toBe(false);
});
