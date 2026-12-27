# The settings files are the person's: read key by key, never written on their own, and one key reads closed

Decided 2026-12-08 (ARCHITECTURE 4.6, 4.8, 4.10).

## Context

`settings.json` and `keybindings.json` are files a person writes, in Twigo's editor or in any other, keeps in their dotfiles and copies between machines, as they do VS Code's.
Twigo's other files are its own: `state.json`, `trust.json`, `protection.json`, `grants.json` and `extensions.json` hold what Twigo wrote for the person, with a version and a fixture, and are moved aside or never written when they cannot be read ([kept files](kept-files.md)).
Neither rule fits a file whose every byte the person typed.

A settings file is often broken for a moment: an editor that writes in place leaves half a file between two writes, a person types a value that does not fit, or a key a newer build knows reaches an older one.
One setting tightens what Twigo lets through, `terminal.usePolicyProxy`, which sends the terminals of `read-write` contexts through the policy proxy, and Twigo must not loosen it because a file broke.

## Decision

- **Where.**
  Both files live in `twigo/` in the person's configuration directory, the same on macOS as on Linux: `$XDG_CONFIG_HOME/twigo/` where that variable is an absolute path, else `~/.config/twigo/` ([XDG base directory specification 0.8](https://specifications.freedesktop.org/basedir/0.8/#variables)).
  Nothing of Twigo's own goes there: its state, trust, protection, grants and audit stay in the app-data directory.
  `Core::new` takes it beside the data and the cache directories.
- **One reader.**
  Both are JSONC, read by one reader (`jsonc-parser`) that allows comments and trailing commas and nothing looser, and keeps the file's order and the place of each value, which reach the webview in UTF-16 code units, as the editor counts them.
  What `jsonc-parser` takes past JSONC with no option against it, the reader refuses itself, as JSON and Monaco do: whitespace other than JSON's between tokens, and a raw control character in a string.
  A leading UTF-8 byte order mark is dropped before the text is read, as Monaco's model drops it ([`acceptChunk`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/editor/common/model/pieceTreeTextBuffer/pieceTreeTextBufferBuilder.ts#L103-L108)), so the places stay the model's, and a save writes it back where the file began with one.
- **One watch.**
  The settings watch is `twigo-kube`'s watch of the files a person or a tool writes, which the kubeconfig's watch and a terminal's share: it follows a symbolic link to a dotfiles directory to its end, the file's own or a directory's above it, again at each change and within about 2 s of a link pointed elsewhere, sees a save by rename, a delete and a re-create, and takes a read that parses to no value, as a text that is empty, cut after a leading comment or cut anywhere else, only once it reads the same twice, and a file that is not there, or such a text after it, no sooner than 2 s after a read first found it missing or could not read it, whatever was read between.
  A read that cannot read the file is taken at once, keeping the values last read, but as those are not the file's it starts those 2 s, or runs them on.
  So an editor that truncates the file and then writes it, a writer that deletes it and makes it whole again within 2 s of that read, as a backup by rename, `stow -R`, a checkout, `stow -D` and then `stow` or a sync client's delete and download may, even one that makes it again empty first and fills it later, and a link to it whose end goes and comes back, or a linked directory removed and made again, are waited out, and the write is taken once it is done.
  A delete followed by a create before the watch reads the delete, 250 to 500 ms after it, it cannot tell from a truncate in place, so an empty text that a later fill follows is taken once it reads the same twice, as a write that stops after its truncate is.
  It is a duty thread under the supervisor, `settings watch`.
- **Key by key.**
  Each top-level key of `settings.json` is read into its type on its own: a value that does not fit leaves that key at its default, and a key Twigo does not know changes nothing else.
  A `[context:<glob>]` section sets the keys a context may, over the top-level values, for the contexts the policy file's glob matcher (`ContextGlob`) says it matches, every matching section in the file's order.
  A file that does not parse, whose top is not an object or that cannot be read keeps the values last read during the run, the defaults at start.
  One behind a symbolic link whose end is missing, as dotfiles that are not mounted or are checked out halfway leave it, cannot be read, while a file that does not exist holds nothing, during the run no sooner than 2 s after a read first found it missing or could not read it, whatever was read between.
  An empty file, or one of comments alone, sets nothing once it has settled, as VS Code reads it ([`doParseContent`](https://github.com/microsoft/vscode/blob/1.144.0/src/vs/platform/configuration/common/configurationModels.ts#L361-L415)), so a person may empty the file to go back to the defaults; a write that stops after its truncate and stays so is read the same way, and such a `keybindings.json` binds nothing.
- **The one key that reads closed.**
  `terminal.usePolicyProxy` reads `true` wherever its value cannot be read: everywhere while the file cannot be read, where a value of it does not fit, and everywhere when a section whose glob does not parse sets it to anything but `false`.
  A terminal says why it got the proxy (`SettingsUnreadable`).
  The policy file and the mode come before the setting, so nothing the person writes turns off what they turn on.
- **Never written on its own, never moved aside.**
  Twigo writes a settings file only when the person saves it from Twigo's editor, and only the text they saved: no migration, formatting or normalizing.
  A save is refused when the file changed on disk since the editor read it, goes through a symbolic link to its end, and keeps an existing file's mode, with `twigo-kube`'s writer, which the kubeconfig's entries share.
  The values follow from the watch reading the saved file, never from the request.
  A file that cannot be read is left where it is.
- **No version and no fixture**, as the files carry none of Twigo's: the keys are what a person's file depends on, so a test pins every key, and a key a release has shipped is never renamed or removed.
- **Problems go by their consumer.**
  Rust decides what `settings.json` sets, so its problems are Rust's: `settings.unreadable` and `settings.invalid` in `problems_watch`, in words that give the place's kind, line and column and never a word of the file, logged as warnings, and gone once a read no longer has them.
  The webview decides what `keybindings.json` binds, since the key and `when` grammars are its own, so Rust sends the rules' shape problems with the rules in `keybindings_watch` and puts nothing in `problems_watch`.

## Why

- One place on both systems lets one dotfiles tree carry the files to a Mac and a Linux machine alike, as [Zed](https://zed.dev/faq) and [Ghostty](https://ghostty.org/docs/config) read theirs from `~/.config` on macOS too; a directory that holds only the person's files can be linked whole, which `~/Library/Application Support/io.twigo.ide/` cannot, since Twigo's own files, the audit and the agents' grants among them, live there.
  The name is one a person types, not the bundle identifier, as the admin's policy file is `Twigo/policy.json`.
- Read whole, one value that does not fit would throw away every other setting until the next save, and a half-written file would flip them all for a moment; read key by key, a mistake costs the key it is in.
- Kept from the last read, a file broken halfway through a save, or deleted, or behind a link whose end goes, and made whole again within 2 s of the first read that found it missing or could not read it, leaves what the person set in force; at start there is nothing earlier to keep, so the defaults hold, and `terminal.usePolicyProxy` reads closed.
- A missing file holds nothing, no sooner than 2 s after the first read that found it missing or could not read it, whatever was read between: taking a deleted file as missing late only loosens what it tightened late, which is safe, and a wait of 2 s rather than a torn text's 200 ms covers a writer that deletes the file and writes it again in two steps within it, as `stow -D` and then `stow` or a sync client's delete and download may, and runs on through a text with no value that follows the missing file, so one that makes the file again empty first and fills it later is covered too.
  It also runs on through a read that cannot read the file, whose values, the last read with `terminal.usePolicyProxy` closed, are not the file's, so a link to it whose end goes and comes back is covered as well.
- A setting that tightens must not loosen when it cannot be read, as a protection file reads closed, but only that one key does: the others are preferences whose defaults lose the person nothing they relied on for safety.
- A file moved aside or rewritten would lose the person's own text, comments and order, which no default gives back; a file left broken costs them only the values Twigo cannot read, and says where.
- A save refused once the file changed keeps an edit made in another editor, which the person would otherwise overwrite without seeing it.
- One watch and one writer for the files a person or a tool writes means a link to a dotfiles directory, an editor's save by rename and a write caught halfway are handled once, for the kubeconfig and the settings alike.

## Consequences

- A person whose `settings.json` does not parse keeps their last settings, sees one notice that says where, and gets every new terminal through the policy proxy until they fix it.
- A value of `terminal.usePolicyProxy` that does not fit sends terminals through the proxy for the contexts it was meant for, not straight to the cluster.
- A key renamed in Rust fails the test that pins the keys, and a renamed key after the first release needs a deprecation that still reads the old name.
- A section with a glob that does not parse sets nothing, and closes the proxy everywhere if it would have turned it on.
- A change of the settings changes no running terminal; a space's forwards read `forwards.onStart` once, at a start.
- A link on the way to a file, other than the system's own in the root directory, is walked again every 2 s, not watched, so a link pointed elsewhere takes up to 2 s to follow, unless its own entry lies in a directory the watch watches, which follows it at that change: on macOS watching the link's directory would bring every file event below it into the watch, the whole home directory for a linked `~/.kube`, and a walk costs an `lstat` per component of every way, again from the root after each link, and a `canonicalize` per way and per link (ARCHITECTURE 5.5).

## Where it is implemented

- `crates/twigo-ipc/src/settings.rs` declares the keys, their defaults and the schema, and `crates/twigo-ipc/tests/ipc/settings.rs` pins them.
- `crates/twigo-core/src/settings.rs` holds the files, their watch, their problems and the commands' methods; `settings/jsonc.rs` the reader, `settings/layers.rs` the layers and the closed key, and `settings/keybindings.rs` the rules' shape.
- `crates/twigo-core/tests/cases/settings-cases.json` holds the reader and the schema to one set of texts.
- `packages/workbench/src/userfiles` holds the two editors, `twigo:///settings` and `twigo:///keybindings`, over Monaco's JSON language and the copy a person has not saved, and `packages/workbench/src/keybindings/user.ts` the rules of `keybindings.json` and their problems.
- `crates/twigo-kube/src/files.rs` holds the watch and the writer; `crates/twigo-policy/src/context_glob.rs` the glob.
- `crates/twigo-core/src/terminal.rs` (`kind`) and `crates/twigo-core/src/forward.rs` (`restore_forwards`) read a context's settings.
