---
paths:
  - "apps/**"
  - "packages/**"
---

# Design tokens

- Colours come only from the tokens in `packages/ui/src/styles/theme.css`; ESLint rejects raw colours elsewhere ([decision](../../docs/decisions/design-tokens.md)).
- A new colour is a token with a light and a dark value, mapped under `@theme inline`.
- Review visual changes in the browser mode on the real core against kind, in both themes (ARCHITECTURE 4.9).
  Reach a state by its recipe in `docs/review-states.md`, never by a recorded or scripted page.
