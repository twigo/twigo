/** The timers one part of a test's backend holds, which it clears as it closes, so that none fires after its test. */
export class Timers {
  readonly #later = new Set<ReturnType<typeof setTimeout>>();
  readonly #every = new Set<ReturnType<typeof setInterval>>();

  later(run: () => void, ms: number): ReturnType<typeof setTimeout> {
    const timer = setTimeout(() => {
      this.#later.delete(timer);
      run();
    }, ms);
    this.#later.add(timer);
    return timer;
  }

  every(run: () => void, ms: number): ReturnType<typeof setInterval> {
    const timer = setInterval(run, ms);
    this.#every.add(timer);
    return timer;
  }

  cancel(timer: ReturnType<typeof setTimeout> | undefined): void {
    if (timer === undefined) return;
    clearTimeout(timer);
    clearInterval(timer);
    this.#later.delete(timer);
    this.#every.delete(timer);
  }

  clear(): void {
    for (const timer of this.#later) clearTimeout(timer);
    for (const timer of this.#every) clearInterval(timer);
    this.#later.clear();
    this.#every.clear();
  }
}
