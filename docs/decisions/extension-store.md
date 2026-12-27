# The store of extensions is one public document, and what it installs is Twigo's own file

Decided 2026-12-27 (ARCHITECTURE 5.3).

## Context

An extension is a file of data that Twigo reads from the person's folder ([decision](extensions.md)).
To get one, a person had to know that it exists, find its repository and copy its folder.

A store in a Kubernetes client learns a lot from its requests: which products a person's clusters run follows from which extensions they look at.
And a store that writes into the folder a person writes into has to tell its own files from theirs before it updates or removes one.

## Decision

- **One repository, [twigo/extensions](https://github.com/twigo/extensions), and one document made from it.**
  The index holds each extension's own `extension.yaml`, logo and examples, and nothing derived from them.
  `twigo-extension index` writes it, and GitHub Pages serves it.
- **Twigo reads the index whole, and only when it has a use for it**: as the Extensions page shows, and as a list opens of a custom kind that nothing describes, at most once an hour.
  It is kept in memory only.
  The request says the address and Twigo's version.
- **What a cluster has a use for is matched in the window**, over the kinds the cluster serves.
- **What is installed is `extensions.json` in the app-data directory**, one of the files Twigo keeps for a person ([kept files](kept-files.md)), with each one's text, logo and examples.
  The folder in the configuration directory stays the person's alone.
- **A person's folder takes the place of an installed extension of its name** while it is there.
- **An update is the store's version where it is not the installed one**, and the person installs it; nothing is updated by itself.
  The checker refuses a version lower than the published one, and a text or a logo that changed under the published version, so no change goes unseen.
- **No signature.**
  The index is trusted as the repository is: by review there, and by HTTPS on the way.
- **The way in is where a person meets the lack**: a link over the list of a kind that nothing describes, once for an extension, and `Extensions` in the palette.
  The side bar has no row for the store.
- **A preview is the extension at work on the person's own objects**, by the code that would draw its page, and on its examples where the cluster has none.

## Why

- **One document is less than what it replaces.**
  With a list of extensions and a file for each, Twigo would need a digest for every file, a second request on Install and an answer for a file that does not match the list.
  Three extensions with their logos and 19 examples are 104,532 bytes, 19,965 gzipped (`twigo-extension index`, then `gzip -c`, 2026-12-27).
- **It tells nobody what a person runs.**
  Every Twigo that asks gets the same bytes, whatever its clusters serve and whatever is installed.
- **Nothing derived is in it**, so no title, version or list of kinds is said in two places, and an older Twigo judges an entry by the same `twigo` field as it does a file.
- **Two places instead of marks in one.**
  Whose an extension is follows from where it is, so Install and Remove cannot touch what a person wrote, and nothing compares a folder with what the store once shipped.
- **An extension runs no code and changes nothing**, so a bad one can mislead a reader, which a signature by the same repository would not prevent.
  Decide this again before an extension may name where a cluster's credential is (ARCHITECTURE 7.2).

## What it costs

- What the store installed does not travel with a person's dotfiles; a folder of their own does.
- The document grows with every extension, and each read takes all of it.
  Twigo takes 16 MiB at most.
- An update waits for the person, who sees it only on the Extensions page.
- The address is fixed by the first release: a server that answers with a redirect is not followed.

## Where it is implemented

- `crates/twigo-extension/src/index.rs` and `check.rs`: the index and the command that writes it.
- `crates/twigo-core/src/extensions/store.rs`: the read of the index and `extensions.json`; `preview.rs` beside it: the preview.
- `crates/twigo-kube/src/client/https.rs`: the request.
- `packages/kube/src/extensions`: the Extensions page and the link over a list.
