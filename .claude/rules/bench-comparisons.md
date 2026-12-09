---
paths:
  - "bench/**"
  - "apps/desktop/bench/**"
  - "docs/bench.md"
---

# Bench comparisons and targets

- Compare two builds with five harness runs a side, alternating, on one kept cluster, with the Mac left alone and the screen unlocked ([decision](../../docs/decisions/bench-comparisons.md)).
  Never from one run a side.
- In a comparison leave out the first run after `twigo-bench fixture apply`.
- Leave out any run whose row of the change window's frames shows a half-speed second, a gap of 100 ms or more, or a page WebKit held visually idle; run it again and name both.
- After a series read the window server's log for pointer and key events over its span, and name and leave out a run or a case launch that has one: `log show --start … --end … --predicate 'process == "WindowServer" AND (eventMessage CONTAINS "Button event" OR eventMessage CONTAINS "Keyboard event" OR eventMessage CONTAINS "Pointer movement started")'`.
- A row differs only when the two sides' ranges do not overlap, and for first paint by more than the batcher's 50 ms step.
  Otherwise report no difference seen, with both ranges.
- Report a range with its command, cluster, fixture, commits and date.
- Measure sizes in rising order on a fresh cluster; never resize one down for a measurement.
- Set a target from five runs of one commit, the first after `fixture apply` among them: a round number about 10 to 20 % above the largest value read, more where the round number below would leave too little, written in `docs/bench.md` with the runs and with a regression it still catches.
  A row that does not grow with the pod count keeps one target at every size.
