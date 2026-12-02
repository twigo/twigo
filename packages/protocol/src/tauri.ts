import { Channel, invoke } from "@tauri-apps/api/core";
import type {
  Backend,
  MessageOf,
  PlainCommand,
  RequestOf,
  ResponseOf,
  SubscriptionCommand,
} from "./backend";
import { toIpcError } from "./error";
import { PAGE_HEADER } from "./generated";

function rethrow(error: unknown): never {
  throw toIpcError(error);
}

/**
 * Rust through Tauri, for the page this webview shows. Its first command asks
 * for the page's id, which every command after it names in a header, so that
 * a command sent before a reload never lands in the page after it. A failed
 * ask answers its command with why, and the next command asks again. The
 * headers are a plain object, since Tauri's `postMessage` fallback sends them
 * as JSON.
 */
export function createTauriBackend(): Backend {
  let page: Promise<Record<string, string>> | undefined;
  const named = () =>
    (page ??= invoke<ResponseOf<"page_id">>("page_id").then(
      (id) => ({ [PAGE_HEADER]: String(id) }),
      (error: unknown) => {
        page = undefined;
        throw error;
      },
    ));
  return {
    async invoke<C extends PlainCommand>(command: C, request: RequestOf<C>) {
      const headers = await named().catch(rethrow);
      return invoke<ResponseOf<C>>(command, { request }, { headers }).catch(
        rethrow,
      );
    },
    async subscribe<C extends SubscriptionCommand>(
      command: C,
      request: RequestOf<C>,
      onMessage: (message: MessageOf<C>) => void,
    ) {
      const headers = await named().catch(rethrow);
      return invoke<ResponseOf<C>>(
        command,
        { request, channel: new Channel(onMessage) },
        { headers },
      ).catch(rethrow);
    },
  };
}
