import { TopRowEnd } from "./TopRowEnd";
import { TopRowStart } from "./TopRowStart";

/** The window's top row where no tabs stand in it, as with no cluster open. */
export function TopRow() {
  return (
    <div
      data-top=""
      data-tauri-drag-region="deep"
      className="flex h-10 shrink-0 items-center justify-between border-b border-border bg-shell pr-1.5"
    >
      <TopRowStart />
      <div className="ml-auto">
        <TopRowEnd />
      </div>
    </div>
  );
}
