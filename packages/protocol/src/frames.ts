/**
 * What says the webview has drawn a batch (ARCHITECTURE 3.5): it runs `run`
 * once, on the webview's next frame. A view acknowledges each batch through
 * the one it is given, and never through a global, so that a test drives the
 * frames and a disposed mock stops them.
 */
export type Frames = (run: () => void) => void;

/** The app's frames: an animation frame, which a hidden window does not run. */
export const animationFrames: Frames = (run) => {
  requestAnimationFrame(() => {
    run();
  });
};
