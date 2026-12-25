# Lists stand by workload, worst first, and say why

Decided 2026-12-25 with the owner (ARCHITECTURE 3.4, 4.1, 4.4).

## Context

A pods list was a flat table by Name: five pods of one crashing Deployment were five rows among hundreds, their word was `CrashLoopBackOff`, and why they crashed was a click and a tab away.
A Deployments list said `3/5` and not what the two others do.
The core already knew the rest: which workload a pod counts under and the line its container left, since the home's attention reads both (4.1).

Three variants were built over the real core and compared side by side: the flat table with its troubled rows first, the pods under their workloads, and cards.
The second was chosen, with one bar in place of the squares of a workload of many pods.

## Decision

- **Pods are grouped by Workload** unless the person chooses otherwise: a row for each workload, closed, that stands for its object.
  Its details, keys, menu and access answers are the object's, so a Deployment is at hand where its pods are seen.
- **How its pods stand is a picture and a number.**
  A square for each pod up to twelve; past twelve one bar of the same width, shared out by state, no state under 6 px.
  The number beside it is exact, and carries the state for whoever does not tell the colours apart.
- **The list's own order is worst first**: failing, pending, healthy, finished, and among the troubled the smaller share of ready pods.
  A sort is the person's, and a header's third click gives the list's order back.
- **A row that fails or waits says why, once**, on a second line, read for the rows in sight alone.
  A pod under its workload repeats neither its reason nor its band.
- **What a row's health is, the core says**, for every kind, in the Health column; the webview keeps no rule of its own.
  A pod that runs and is not ready waits.
- **Events are a feed**, newest first, with the object they speak of and their message whole.
- **A wide window leaves its free room at the rows' end**: columns stand beside the name they speak of, and grow only to what their texts ask.

## Why

- Kubernetes itself reports by workload: a person acts on the Deployment, and one bad revision is one thing that is wrong, however many pods show it.
- Squares let twelve pods be counted at a glance; two hundred cannot be, and would be drawn as two hundred elements a row, while a bar's shares still say how much is wrong and the number says how many.
- The reason is read only for rows in sight and kept by restart count or resource version, and by one reader with the home, so a list that stands open over a thousand crashing pods reads the logs of the thirty it shows.
- The core orders, groups and lines the rows because the webview holds only a window of them; it sends the sequence as runs of alike items, so that every height is known before a row loads and nothing moves under the pointer.

## Consequences

- A pods list grouped by Workload reads the ReplicaSets of its scope too, as a Deployments list does; without them a pod's `pod-template-hash` names its Deployment, and a controller of ReplicaSets that Kubernetes does not ship is known only with them.
- A workload's row is made of its pods alone, so it cannot say what only the object says: how many replicas it wants, or that a Job is suspended.
- What a pod's Status means is one rule in `twigo_kinds::pod::health`, and the tone the webview draws the word in is held to it by `pod-status-cases.json`.
