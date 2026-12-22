/** A control's box, and what it takes under the pointer, with the focus and while it shows what it opens. */
interface Look {
  readonly box: string;
  readonly live: string;
}

/** A control at the end of the window's top row, bare as its words and its icon. */
export const ROW_BUTTON: Look = {
  box: "flex h-6 items-center gap-1.5 rounded-md px-2 text-xs whitespace-nowrap",
  live: "outline-none hover:bg-row-hover focus-visible:shadow-[var(--focus-ring)] aria-expanded:bg-row-active",
};

/** A row of the side bar's foot, in line with the rows of its places. */
export const FOOT_ROW: Look = {
  box: "relative isolate flex min-h-[26px] w-full items-start gap-2 py-[5px] pr-3.5 pl-3 text-left text-xs before:absolute before:inset-x-1.5 before:inset-y-0 before:-z-10 before:rounded-md",
  live: "outline-none hover:before:bg-row-hover focus-visible:shadow-[inset_var(--focus-ring)] aria-expanded:before:bg-row-active",
};
