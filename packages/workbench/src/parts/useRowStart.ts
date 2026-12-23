import { useChanges, useWorkbench } from "../react";

/** Where the window's own buttons end on macOS (`trafficLightPosition` in `tauri.conf.json`), and the space after them. */
const WINDOW_BUTTONS = 84;
const EDGE = 6;

/** The space before what the window's top row starts with. The buttons are the system's, so the interface zoom does not move them. */
export function useRowStart(): number {
  const { platform, zoom } = useWorkbench();
  useChanges(zoom.changes);
  return platform === "mac" ? WINDOW_BUTTONS / zoom.factor : EDGE;
}
