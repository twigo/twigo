/**
 * What an element takes where nothing lays it out: a hidden copy of a part's
 * stage about what it draws, 8 px a character, 16 an icon and 24 a button that
 * it holds the place of, between its own paddings, and any other element the
 * window's width.
 */
export const takes = (window: number) => (element: HTMLElement) => {
  const { paddingLeft, paddingRight } = element.style;
  return element.parentElement?.getAttribute("aria-hidden") === "true"
    ? (parseFloat(paddingLeft) || 0) +
        (parseFloat(paddingRight) || 0) +
        8 * element.textContent.length +
        16 * element.querySelectorAll("svg").length +
        24 * element.querySelectorAll(":scope > :empty").length
    : window;
};
