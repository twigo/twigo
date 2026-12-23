import {
  useCallback,
  useLayoutEffect,
  useReducer,
  useRef,
  useState,
  useSyncExternalStore,
} from "react";
import { flushSync } from "react-dom";
import { CUT_PENDING } from "../components/cut-in-the-middle";

/** Spare width a fuller stage needs before it comes back, so that a width on a boundary does not flicker. */
export const STAGE_MARGIN = 16;

/** The hidden box of a part's stages at their natural size, one child each, which `useStage` reads. */
export const STAGE_COPIES =
  "pointer-events-none invisible absolute top-0 left-0 h-0 overflow-hidden";

/** The two widths that are each rounded to a pixel when a stage's width is held against the room. */
const ROUNDED = 1;

/**
 * Draws `redraw` at the start of the next frame, before that frame's layout
 * and the delivery of its observers, so that the frame after the one that
 * reported a resize paints the stage its new width decides. A store change
 * would render inside the delivery that reported the resize and take along the
 * updates that `useWidth` has pending, which resize what lies above the
 * observer: Chrome then reports "ResizeObserver loop completed with undelivered
 * notifications". A plain update waits for React's scheduler, which leaves
 * frames at the old stage.
 */
function nextFrame(redraw: () => void) {
  const waiting = new Set<number>();
  return {
    schedule() {
      const frame = requestAnimationFrame(() => {
        waiting.delete(frame);
        flushSync(redraw);
      });
      waiting.add(frame);
    },
    cancel() {
      for (const frame of waiting) cancelAnimationFrame(frame);
      waiting.clear();
    },
  };
}

/**
 * An element's width, read as it is attached, in the render that follows, so
 * that what a stage decides never paints one stage first, and as it resizes, at
 * the start of the next frame (`nextFrame`). A width of 0 is no layout, as with
 * a tab that dockview detaches while another shows, and the width the element
 * had stays.
 */
export function useClientWidth(element: HTMLElement | null): number {
  const held = useRef<{ element: HTMLElement | null; width: number }>({
    element,
    width: 0,
  });
  const [, redraw] = useReducer((count: number) => count + 1, 0);
  return useSyncExternalStore(
    useCallback(() => {
      if (!element) return () => undefined;
      const next = nextFrame(redraw);
      const observer = new ResizeObserver(() => {
        const width = element.clientWidth;
        if (width > 0 && width !== held.current.width) next.schedule();
      });
      observer.observe(element);
      return () => {
        observer.disconnect();
        next.cancel();
      };
    }, [element]),
    () => {
      if (held.current.element !== element)
        held.current = { element, width: 0 };
      const width = element?.clientWidth ?? 0;
      if (width > 0) held.current.width = width;
      return held.current.width;
    },
  );
}

/** The widths of a box's children, the array it was given when they are the same: a child that is not laid out keeps the width it had, and one that holds a cut waiting for its font is none measured, 0. */
function widthsOf(
  box: HTMLElement | null,
  was: readonly number[],
): readonly number[] {
  const read = [...(box?.children ?? [])].map((child, index) =>
    child.querySelector(`[${CUT_PENDING}]`) !== null
      ? 0
      : child.clientWidth > 0
        ? child.clientWidth
        : (was[index] ?? 0),
  );
  return read.length === was.length &&
    read.every((width, index) => width === was[index])
    ? was
    : read;
}

/**
 * The widths of an element's children, read as `useClientWidth` reads one: the
 * hidden copies of a part's stages, one child each. A child that is not laid
 * out keeps the width it had. A child that holds a text whose cut waits for its
 * font (`CUT_PENDING`) is none measured, 0, until the font is read: it would
 * count a name whole that its cut then shortens.
 * `content` names what the children draw: once it is another, they are all
 * none measured until the commit that draws it, since what they measure
 * before is the last content's.
 */
export function useChildWidths(
  box: HTMLElement | null,
  content: string,
): readonly number[] {
  const held = useRef<{
    box: HTMLElement | null;
    content: string;
    drawn: boolean;
    widths: readonly number[];
  }>({ box, content, drawn: true, widths: [] });
  const [, redraw] = useReducer((count: number) => count + 1, 0);
  useLayoutEffect(() => {
    held.current.drawn = true;
  });
  return useSyncExternalStore(
    useCallback(
      (changed: () => void) => {
        if (!box) return () => undefined;
        const next = nextFrame(redraw);
        const observer = new ResizeObserver(() => {
          const { drawn, widths } = held.current;
          if (drawn && widthsOf(box, widths) !== widths) next.schedule();
        });
        for (const child of box.children) observer.observe(child);
        const pending = new MutationObserver(changed);
        pending.observe(box, {
          subtree: true,
          attributes: true,
          attributeFilter: [CUT_PENDING],
        });
        return () => {
          observer.disconnect();
          pending.disconnect();
          next.cancel();
        };
      },
      [box],
    ),
    () => {
      if (held.current.box !== box)
        held.current = { box, content, drawn: true, widths: [] };
      else if (held.current.content !== content)
        held.current = { box, content, drawn: false, widths: [] };
      if (held.current.drawn)
        held.current.widths = widthsOf(box, held.current.widths);
      return held.current.widths;
    },
  );
}

/**
 * The fullest stage whose width fits `room`, where `needs` holds the width
 * each takes with its cut texts at their floors; a fuller stage than `current`
 * only with `STAGE_MARGIN` to spare, unless `held` is false, as `current` was
 * not decided from measured widths. The last stage when none fits, and
 * `current` until the room and every stage are measured.
 */
export function fitStage(
  needs: readonly number[],
  room: number,
  current: number,
  held = true,
): number {
  if (room <= 0 || needs.length === 0 || needs.some((need) => need <= 0))
    return current;
  const fits = needs.findIndex(
    (need, stage) =>
      need + ROUNDED + (held && stage < current ? STAGE_MARGIN : 0) <= room,
  );
  return fits < 0 ? needs.length - 1 : fits;
}

/**
 * The stage a line is drawn at: the fullest of `stages` whose width fits
 * `room`, by `copies`, the hidden box that holds each stage drawn at its
 * narrowest, one child each. Neither the room nor a copy is changed by the
 * stage. The margin before a fuller stage holds a change of room and a copy
 * that came out another width, as an age does that crosses into another range;
 * it holds nothing for another `content`, whose copies are not measured until
 * drawn, nor for a copy whose cut waits for its font: the line takes the
 * fullest stage that fits. `settled` says that every copy is measured.
 */
export function useStage<S>(
  stages: readonly [S, ...S[]],
  room: HTMLElement | null,
  copies: HTMLElement | null,
  content: string,
): { at: number; stage: S; settled: boolean } {
  const width = useClientWidth(room);
  const needs = useChildWidths(copies, content);
  const [decided, setDecided] = useState({ needs, at: 0 });
  const held =
    decided.needs.length === needs.length &&
    decided.needs.every((need) => need > 0);
  const at = fitStage(needs, width, decided.at, held);
  if (at !== decided.at || needs !== decided.needs) setDecided({ needs, at });
  return {
    at,
    stage: stages[at] ?? stages[0],
    settled: needs.length > 0 && needs.every((need) => need > 0),
  };
}
