import host from "virtual:twigo-host";
import type { Backend } from "@twigo/protocol";
import { createSocketBackend } from "@twigo/protocol/socket";

/** The backend of `vite --mode browser`: the host that `devhost.ts` started. */
export function developmentBackend(onClose: () => void): Backend {
  return createSocketBackend({ ...host, onClose });
}
