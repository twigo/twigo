import type { Backend, Settings } from "@twigo/protocol";
import { Changes } from "../changes";
import { Watch } from "../watch";

/**
 * The settings the webview reads, as `settings.json` sets them
 * (ARCHITECTURE 4.8). Rust reads the file and follows it, and sends the
 * values it left of it, so a value that does not fit its key is the key's
 * default here already.
 */
export class UserSettings {
  readonly changes = new Changes();
  #values: Settings | undefined;

  constructor(private readonly backend: Backend) {}

  /** The values the window was built on: `watch` has resolved before anything reads them. */
  get values(): Settings {
    if (!this.#values) throw new Error("the settings have not arrived");
    return this.#values;
  }

  /** Follows the settings: Rust sends them at once and again at each change, and this resolves with the first. */
  async watch(): Promise<void> {
    let arrived: () => void = () => undefined;
    const first = new Promise<void>((resolve) => {
      arrived = resolve;
    });
    const take = (next: Settings) => {
      this.#values = next;
      this.changes.emit();
      arrived();
    };
    const watch = new Watch<null, Settings>(
      (on) => this.backend.subscribe("settings_watch", null, on),
      take,
    );
    const { early } = await watch.start();
    const latest = early[early.length - 1];
    if (latest) take(latest);
    await first;
  }
}
