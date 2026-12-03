import host from "virtual:twigo-host";
import type { Backend } from "@twigo/protocol";
import { createSocketBackend, type SocketClose } from "@twigo/protocol/socket";

/**
 * The backend of `vite --mode browser`: the host that `devhost.ts` started,
 * with the token the page was opened with, in its URL's fragment. None when
 * the page has no token.
 */
export function developmentBackend(
  onClose: (closed: SocketClose) => void,
): Backend | undefined {
  const token = new URLSearchParams(location.hash.slice(1)).get("token");
  return token ? createSocketBackend({ ...host, token, onClose }) : undefined;
}
