/** The timers a test's frames hold, which it clears when the test ends, so that none fires after it. */
export class Timers {
  readonly #later = new Set<ReturnType<typeof setTimeout>>();

  later(run: () => void, ms: number): void {
    const timer = setTimeout(() => {
      this.#later.delete(timer);
      run();
    }, ms);
    this.#later.add(timer);
  }

  clear(): void {
    for (const timer of this.#later) clearTimeout(timer);
    this.#later.clear();
  }
}
