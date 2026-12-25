import type {
  Backend,
  ContextAuth,
  DeniedPlugin,
  ExecPlugin,
  ExecReview,
  ReviewedPlugin,
} from "@twigo/protocol";
import { Changes } from "./changes";
import type { Spaces } from "./spaces/store";
import { newest, Watch } from "./watch";

/** How long a silent sign-in runs before it is said to wait for the person. */
const ASKS_AFTER_MS = 2000;
/** How long a plugin that signs nobody in runs before it can be cancelled from the line. */
const SILENT_AFTER_MS = 5000;
/** How long a run that gave a credential still reads as running: the views say what they met before it for a moment more. */
const HELD_MS = 500;

/**
 * How the active space's context gets its credentials (ARCHITECTURE 6.2), as
 * Rust reports it, and the review of untrusted plugins on the first start.
 */
export class Credentials {
  readonly changes = new Changes();
  #context: string | undefined;
  #auth: ContextAuth = { state: "none" };
  #answered = false;
  /**
   * Counts the times a credential came after none or after a failed run, so
   * views that failed ask again. A run that a rejected credential set off by
   * itself does not count: against a server that keeps refusing fresh
   * credentials, asking again would run the plugin again, forever.
   */
  #ready = 0;
  /** How the active plugin's last run ended, if one did since it became active. */
  #settled: "ready" | "failed" | undefined;
  #review: readonly ReviewedPlugin[] = [];
  #denied: readonly DeniedPlugin[] = [];
  /** The context whose untrusted plugin the trust prompt shows, once per activation. */
  #prompted: string | undefined;
  /** The plugin the open trust prompt shows; it closes if the kubeconfig changes it. */
  #prompt: ExecPlugin | undefined;
  #asking = false;
  #arming: ReturnType<typeof setTimeout> | undefined;
  /** A run that has just given a credential, as it read while it ran. */
  #held: { readonly auth: ContextAuth; readonly asking: boolean } | undefined;
  #holding: ReturnType<typeof setTimeout> | undefined;
  /**
   * The last watch asked for, which the next waits on: Rust keeps one
   * follower per page, that of the follow that took its turn last, and two
   * watches in flight may take their turns in either order, so the next is
   * sent only once the one before has answered, and not at all for a context
   * left meanwhile.
   */
  #watching: Promise<void> = Promise.resolve();
  /** The active context's watch, which Rust cannot stop: a context left closes it, so what it still sends is not heard. */
  #following: Watch<ContextAuth> | undefined;

  constructor(
    private readonly backend: Backend,
    private readonly spaces: Spaces,
    private readonly onError: (error: unknown) => void,
  ) {}

  get context(): string | undefined {
    return this.#context;
  }

  get auth(): ContextAuth {
    return this.#auth;
  }

  /** Whether Rust has told the credentials of {@link context}. */
  get answered(): boolean {
    return this.#answered;
  }

  /**
   * Whether the run of a plugin needs the person: one that signs in printed
   * something, has run for a moment, or was asked for, and one that signs
   * nobody in has run long.
   */
  get asking(): boolean {
    return this.#asking;
  }

  /**
   * What the line over a view reads in place of `auth` and `asking`: a run
   * that has just given a credential still reads as running.
   */
  get forLine(): { readonly auth: ContextAuth; readonly asking: boolean } {
    return this.#held ?? { auth: this.#auth, asking: this.#asking };
  }

  get ready(): number {
    return this.#ready;
  }

  /** The plugins the first start's review lists; empty once answered. */
  get review(): readonly ReviewedPlugin[] {
    return this.#review;
  }

  /** The plugins kuberc denies, which the review shows apart; empty once answered. */
  get denied(): readonly DeniedPlugin[] {
    return this.#denied;
  }

  /** The plugin the open trust prompt shows, if it is open. */
  get prompt(): ExecPlugin | undefined {
    return this.#prompt;
  }

  setTrustOpen(open: boolean): void {
    this.#prompt =
      open && this.#auth.state === "untrusted" ? this.#auth.plugin : undefined;
    this.changes.emit();
  }

  /** Follows the active space, and asks for the review. */
  async start(): Promise<void> {
    // First, so that the review, not the prompt, asks about the active
    // space's plugin.
    const review: ExecReview = await this.backend.invoke("exec_review", null);
    if (!review.reviewed) {
      this.#review = review.plugins;
      this.#denied = review.denied;
    }
    this.spaces.changes.subscribe(() => {
      this.#follow();
    });
    this.#follow();
  }

  /**
   * Trusts the plugins of `digests` and closes the review; a plugin left
   * out asks when its space opens next. The active space's plugin, if
   * trusted, signs in at once, as "Trust and connect" does.
   */
  async answerReview(digests: readonly string[]): Promise<void> {
    const context = this.#context;
    const active =
      this.#auth.state === "untrusted" ? this.#auth.plugin.digest : undefined;
    this.#review = [];
    this.#denied = [];
    this.#prompted = context;
    this.changes.emit();
    try {
      await this.backend.invoke("exec_trust", [...digests]);
      if (context !== undefined && active && digests.includes(active)) {
        await this.#signIn(context);
      }
    } catch (error) {
      this.onError(error);
    }
  }

  /**
   * Trusts the plugin of `digest`, the one the prompt showed, and signs in
   * with it; nothing happens if the kubeconfig changed it since.
   */
  async trust(digest: string): Promise<void> {
    const context = this.#context;
    const auth = this.#auth;
    if (
      context === undefined ||
      auth.state !== "untrusted" ||
      auth.plugin.digest !== digest
    ) {
      return;
    }
    this.#prompt = undefined;
    this.changes.emit();
    try {
      await this.backend.invoke("exec_trust", [digest]);
      await this.#signIn(context);
    } catch (error) {
      this.onError(error);
    }
  }

  async signIn(): Promise<void> {
    const context = this.#context;
    if (context === undefined) return;
    try {
      await this.#signIn(context);
    } catch (error) {
      this.onError(error);
    }
  }

  async cancel(): Promise<void> {
    const context = this.#context;
    if (context === undefined) return;
    try {
      await this.backend.invoke("context_sign_in_cancel", context);
    } catch (error) {
      this.onError(error);
    }
  }

  /** Runs `context`'s plugin, which the person asked for. */
  async #signIn(context: string): Promise<void> {
    const plugin = "plugin" in this.#auth ? this.#auth.plugin : undefined;
    if (context === this.#context && plugin?.signsIn !== false) {
      this.#setAsking(true);
    }
    try {
      await this.backend.invoke("context_sign_in", context);
    } catch (error) {
      if (context === this.#context) this.#setAsking(false);
      throw error;
    }
  }

  #setAsking(asking: boolean): void {
    this.#asking = asking;
    this.changes.emit();
  }

  /** Says that the run needs the person once it has gone on for `after`; a switch of space clears it. */
  #arm(since: string, after: number): void {
    clearTimeout(this.#arming);
    const left = Date.parse(since) + after - Date.now();
    this.#arming = setTimeout(
      () => {
        this.#setAsking(true);
      },
      Math.max(0, left),
    );
  }

  #hold(auth: ContextAuth, asking: boolean): void {
    this.#held = { auth, asking };
    this.#holding = setTimeout(() => {
      this.#held = undefined;
      this.changes.emit();
    }, HELD_MS);
  }

  #release(): void {
    clearTimeout(this.#holding);
    this.#held = undefined;
  }

  #follow(): void {
    const contexts = this.spaces.active?.contexts ?? [];
    const context = contexts.length === 1 ? contexts[0] : undefined;
    if (context === this.#context) return;
    this.#context = context;
    this.#following?.close();
    this.#following = undefined;
    this.#auth = { state: "none" };
    this.#answered = false;
    this.#settled = undefined;
    this.#asking = false;
    this.#prompt = undefined;
    clearTimeout(this.#arming);
    this.#release();
    this.#prompted = undefined;
    this.changes.emit();
    if (context === undefined) return;
    this.#watching = this.#watching.then(() =>
      context === this.#context ? this.#watch(context) : undefined,
    );
  }

  async #watch(context: string): Promise<void> {
    const watch = new Watch<ContextAuth>(
      (on) => this.backend.subscribe("context_auth_watch", context, on),
      (next) => {
        this.#set(context, next);
      },
    );
    this.#following = watch;
    try {
      const answered = await watch.start();
      if (!watch.closed) this.#set(context, newest(answered));
    } catch (error) {
      this.onError(error);
    }
  }

  #set(context: string, next: ContextAuth): void {
    const was = this.#auth;
    const asking = this.#asking;
    this.#auth = next;
    this.#answered = true;
    const status = next.state === "plugin" ? next.status : undefined;
    const signsIn = next.state === "plugin" && next.plugin.signsIn;
    const previous = was.state === "plugin" ? was.status.state : undefined;
    if (status?.state === "running") {
      // A plugin that may ask needs the person once it prints, or after a
      // moment without a credential: a browser flow often prints nothing. One
      // that signs nobody in does once it runs long, so as to be cancelled.
      if (signsIn && status.output.trim() !== "") this.#asking = true;
      else if (previous !== "running") {
        this.#arm(status.since, signsIn ? ASKS_AFTER_MS : SILENT_AFTER_MS);
      }
    } else {
      clearTimeout(this.#arming);
    }
    if (status?.state === "ready" || status?.state === "failed") {
      this.#asking = false;
    }
    // Another plugin, or none, has had no run yet.
    if (
      next.state !== "plugin" ||
      (was.state === "plugin" && was.plugin.digest !== next.plugin.digest)
    ) {
      this.#settled = undefined;
      this.#release();
    } else if (status?.state === "running" || status?.state === "failed") {
      this.#release();
    } else if (status?.state === "ready" && previous === "running") {
      this.#hold(was, asking);
    }
    if (status?.state === "ready") {
      if (this.#settled !== "ready") this.#ready++;
      this.#settled = "ready";
    }
    if (status?.state === "failed") this.#settled = "failed";
    // A prompt whose plugin the kubeconfig changed closes rather than show
    // another command under the person's hand.
    if (
      this.#prompt &&
      (next.state !== "untrusted" || next.plugin.digest !== this.#prompt.digest)
    ) {
      this.#prompt = undefined;
    }
    if (next.state === "untrusted" && this.#prompted !== context) {
      this.#prompted = context;
      if (this.#review.length === 0 && this.#denied.length === 0) {
        this.#prompt = next.plugin;
      }
    }
    this.changes.emit();
  }
}
