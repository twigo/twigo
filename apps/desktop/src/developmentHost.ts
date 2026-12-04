import host from "virtual:twigo-host";
import type { Backend } from "@twigo/protocol";
import { createSocketBackend, type SocketClose } from "@twigo/protocol/socket";

/** The host's token: 64 hex characters. */
const TOKEN = /^[0-9a-f]{64}$/i;

/**
 * The backend of `vite --mode browser`: the host that `devhost.ts` started,
 * with the token the page was opened with, in its URL's fragment. None when
 * the page has no token, or one that is not the host's kind: a character such
 * as a space or a comma makes the protocol it is offered as invalid, so
 * `new WebSocket` throws and the page stays blank.
 */
export function developmentBackend(
  onClose: (closed: SocketClose) => void,
): Backend | undefined {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  return token !== null && TOKEN.test(token)
    ? createSocketBackend({ ...host, token, onClose })
    : undefined;
}
