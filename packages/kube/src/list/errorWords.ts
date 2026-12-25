import type { ErrorCode, ServerStatus } from "@twigo/protocol";

export interface Failure {
  readonly code: ErrorCode;
  readonly server?: ServerStatus | undefined;
}

const CAUSES: Partial<Record<ErrorCode, string>> = {
  "connect.refused": "connection refused",
  "connect.unresolved": "name does not resolve",
  "connect.timeout": "timed out",
  "connect.certificate": "certificate not trusted",
  "connect.tls": "TLS handshake failed",
  "connect.proxy": "proxy failed",
  "connect.lost": "connection lost",
  "connect.other": "unreachable",
  "server.unauthorized": "not signed in",
};

function reasonOf(server: ServerStatus | undefined): string | undefined {
  return server?.reason === "" ? undefined : server?.reason;
}

/** Why a list waits, in a few words; the server's own reason where it answered. */
export function causeWords({ code, server }: Failure): string {
  return CAUSES[code] ?? reasonOf(server) ?? code;
}

/** What is wrong, in a word or two: by the code where it says more than its family does. */
const TROUBLES: Readonly<Record<string, string>> = {
  connect: "unreachable",
  credentials: "not signed in",
  "server.unauthorized": "not signed in",
  "server.forbidden": "access denied",
  server: "server error",
  kubeconfig: "kubeconfig error",
  context: "kubeconfig error",
  kuberc: "kuberc error",
};

export const familyOf = (code: ErrorCode): string =>
  code.slice(0, code.indexOf("."));

/** What a failure is to the cluster it comes from, for its card: `unreachable`. */
export function troubleWords({ code }: Failure): string {
  return TROUBLES[code] ?? TROUBLES[familyOf(code)] ?? "error";
}

/** What a failure is to a list: the server's own reason where it answered, as kubectl names what refused. */
export function errorLabel(error: Failure): string {
  const words = troubleWords(error);
  return (
    reasonOf(error.server) ??
    `${words.charAt(0).toUpperCase()}${words.slice(1)}`
  );
}

export function caused(cause: Failure | undefined): string {
  return cause ? ` · ${causeWords(cause)}` : "";
}
