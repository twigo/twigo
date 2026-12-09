# A bench comparison is five runs a side, and a target is set from five runs

Decided 2026-12-09.

## Context

The harness's rows move from run to run with nothing changed.
In five runs at each size on one commit and one cluster (2026-12-09, kind 1.37 with 60 kwok nodes, an Apple M4 Max, [bench](../bench.md#results-on-the-fixture)), first paint read 343 to 544 ms at 5,000 pods and 969 to 1,297 ms at 20,000, and webview memory 198 to 275 MB at 5,000.
One run before a change and one after it cannot tell a change from that spread.

The same runs showed two things that a series has to allow for:

- The first run after `twigo-bench fixture apply` read the lowest first paint of its five at each size: 343, 969 and 2,404 ms, against 480 to 544, 1,026 to 1,297 and 2,810 to 2,864 ms in the four after it.
  Why was not looked into.
- A cluster that was resized down and up again holds more than a fresh one: etcd's storage at 50,000 pods was 754 MiB on a fresh cluster and 1,287 MiB on one resized to 20,000 and back ([what it costs](../bench.md#what-it-costs)).

## Decision

- **A comparison is five runs a side, alternating**, A B A B and so on, on one kept cluster (`bench/harness.sh --pods N <kubeconfig>` from each side's checkout), with the Mac left alone and the screen unlocked.
  The first run after `twigo-bench fixture apply` is not counted, since it reads apart from the rest.
- **A run counts** only when it ended with its report and its row of the change window's frames shows no half-speed second, no gap of 100 ms or more, and a page WebKit never held visually idle ([WebKit's record of the page](../bench.md#webkits-record-of-the-page)).
  A run that does not count is run again, and both are named.
- **Whether the Mac was left alone is read, not assumed.**
  After a series the window server's log is read for a person's input over its span, the trackpad's and the keyboard's, and a run or a case launch that has any is named and left out.
- **A difference is two ranges that do not overlap.**
  A row differs between the sides when every value of one side lies beyond every value of the other, and for a row that moves in steps, by more than a step: first paint moves in the batcher's 50 ms.
  Anything less is reported as no difference seen, with both ranges.
- **A result is reported as its range**, with the command, the cluster and fixture, the commits and the date.
- **Sizes are measured in rising order on a fresh cluster**, 5,000, then 20,000, then 50,000, and a cluster is never resized down for a measurement.
- **A target is set from five runs of one commit**: a round number with room above the largest value read, about 10 to 20 %, more where the round number below would leave too little.
  The five include the first run after `fixture apply`, which is left out only of a comparison: no target of 2026-12-09 would move without it, since it read the lowest first paint of its five and, in the other rows, no value above the other four's.
  It is written down with the runs it came from and with a regression it still catches.
  A row that does not grow with the pod count keeps one target at every size.

## Why

- Two sets of five from one distribution fall apart, every value of one beyond every value of the other, in 2 of the 252 ways ten values split into five and five, so for one row a range that does not overlap is wrong by chance less than once in a hundred comparisons.
  It needs no assumption about how a row is distributed, which five values could not support.
- Alternating puts whatever drifts over a series, the cluster's state or the machine's, on both sides alike.
- A target fitted to the spread fails on noise, and a run that fails for no reason teaches people to run it again; room above the worst run keeps a failure meaning a regression.
- The frames row is how a run says that WebKit, not the app, slowed the page: a page WebKit holds visually idle draws at half speed, and the change row reads its frames ([the window](../bench.md#the-window)).
- The fifteen runs were taken as unattended, and the window server's log showed a person clicking into Terminal and then into the bench window during one case launch ([the cases](../bench.md#the-cases-at-20000-and-50000-pods)): its two CPU cells read the highest of their five.

## Consequences

- A comparison at 50,000 pods is eleven runs of about 17 minutes each, a little over three hours on one machine that nobody uses meanwhile.
- A change smaller than a row's spread is not shown by the harness; it needs a measurement of its own.
- A regression inside a target's room passes: the targets catch what the lines beside them say, and no less.

## Where it is implemented

- `Pods::targets` in `bench/harness/src/report.rs` and the test `a_run_is_judged_by_the_column_of_its_pod_count`.
- [bench](../bench.md#results-on-the-fixture): the runs, the ranges and each target's line.
