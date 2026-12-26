# Colours come only from the tokens in packages/ui

Decided 2026-10-31, in step 5 of M0 (ARCHITECTURE 4.9).

## Decision

- `packages/ui/src/styles/theme.css` holds every colour, for light and dark, and maps it into Tailwind under `@theme inline`.
- Outside `packages/ui`, ESLint rejects raw colours:
  - in TypeScript: colour functions such as `oklch()`, Tailwind palette utilities such as `bg-red-500`, named colours in arbitrary values such as `bg-[red]` and in JSX `style` colour properties, and hex colours where a colour must be, the whole string or an arbitrary value, so `issue #123` passes;
  - in CSS: hex colours, colour functions and named colours, also in custom properties, and palette utilities in `@apply`.
- `var(--token)` and `color-mix()` over tokens stay allowed.
- A new colour is a new token, with both themes, in `theme.css`.
- The brand has two values: `--brand` for its text, rings and tints, and `--brand-fill` for what is filled with it, on which `--brand-foreground`, white, stands in both themes (2026-12-26).
  The dark theme's `--brand` is light enough to read as text on its surfaces, so white on it reads 2.38:1 (colorjs.io 0.7.1 on the 8-bit sRGB colours, 2026-12-26), and its fill is a step darker.
  `packages/ui/src/styles/roles.test.ts` holds the text on the fill at 4.5:1 and the fill at 3:1 against the editor, the shell and a popover, in both themes.
- An editor's text selection, Monaco's in the YAML and diff editors, takes `--selection`, a tint of the brand, and not the list's neutral `--selected`: it is selected text, which is neither a link nor a selected row, so blue is fine there, and the rule that leaves the brand to matches, focus and primary actions is about text.
  It stands apart from `--row-active`, the fill Monaco draws on the other occurrences of the selected text, by at least the step the brand tint of the row's selection gave before it went neutral, 1.088 in light and 1.263 in dark over the editor (WCAG 2 ratio, colorjs.io 0.7.1 on the tokens of `origin/main` at `2cc73b59`, 2026-12-12); `packages/ui/src/styles/roles.test.ts` holds that and the content and support roles at 4.5:1 on it.

## Why

The design language (D8) re-skins from the brand's values and keeps data near-monochrome.
A colour written at a call site escapes both: it ignores the theme and breaks the restraint rules without anyone deciding to.
The rule lives in `eslint.config.js` and reads the palette names from `tailwindcss/colors` and the CSS colour names from `color-name`, so neither list is copied by hand.
