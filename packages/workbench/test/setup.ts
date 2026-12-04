import { dismissToasts, ResizeObserver } from "@twigo/ui/testing";
import { afterEach } from "vitest";

globalThis.ResizeObserver = ResizeObserver;

afterEach(dismissToasts);

Element.prototype.scrollIntoView = () => undefined;

// jsdom has no OffscreenCanvas: a character is 8 px wide, half an em at jsdom's 16 px.
globalThis.OffscreenCanvas = class {
  getContext() {
    return {
      font: "",
      measureText: (text: string) => ({ width: 8 * text.length }),
    };
  }
} as unknown as typeof OffscreenCanvas;
