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
import type { PageId } from "./generated";
import { PAGE_HEADER, PAGE_ID_COMMAND, SEND_HEADER } from "./generated";

function rethrow(error: unknown): never {
  throw toIpcError(error);
}

/** The commands this document has sent, by which each names its number. */
let sent = 0;

/** The headers of the document's next command, which takes the next number as it goes. */
function headers(page: string): Record<string, string> {
  sent += 1;
  return { [PAGE_HEADER]: page, [SEND_HEADER]: String(sent) };
}

/**
 * Rust through Tauri, for the page this webview shows. Its first command asks
 * for the page's id, which every command after it names in a header, so that
 * a command sent before a reload never lands in the page after it, and beside
 * it its number in the document, from 1, so that the shell runs it once,
 * though Tauri sends it again when its `fetch` fails, as a reload fails every
 * one in flight. A failed ask answers its command with why, and the next
 * command asks again. The headers are a plain object, since Tauri's
 * `postMessage` fallback sends them as JSON.
 */
export function createTauriBackend(): Backend {
  let page: Promise<string> | undefined;
  const named = () =>
    (page ??= invoke<PageId>(PAGE_ID_COMMAND).then(String, (error: unknown) => {
      page = undefined;
      throw error;
    }));
  return {
    async invoke<C extends PlainCommand>(command: C, request: RequestOf<C>) {
      const id = await named().catch(rethrow);
      return invoke<ResponseOf<C>>(
        command,
        { request },
        { headers: headers(id) },
      ).catch(rethrow);
    },
    async subscribe<C extends SubscriptionCommand>(
      command: C,
      request: RequestOf<C>,
      onMessage: (message: MessageOf<C>) => void,
    ) {
      const id = await named().catch(rethrow);
      return invoke<ResponseOf<C>>(
        command,
        { request, channel: new Channel(onMessage) },
        { headers: headers(id) },
      ).catch(rethrow);
    },
  };
}
