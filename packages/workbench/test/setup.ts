import { ResizeObserver } from "@twigo/ui/testing";

globalThis.ResizeObserver = ResizeObserver;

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
