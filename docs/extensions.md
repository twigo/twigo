# Writing an extension

An extension tells Twigo about the kinds of one product: where they stand in the side bar, how their objects are doing, what an object's page says first, and what a person can do with an object.
It is a folder of declarations.
Where a fact has to be computed, it is a [CEL](https://cel.dev) expression that Twigo evaluates over what it has already read.
An extension runs no code, and by itself it reads nothing and changes nothing in a cluster: an [action](#actions) says what to write, and Twigo asks the person, sends it and follows it.

[Cluster API's extension](../crates/twigo-extension/tests/extensions/cluster-api/extension.yaml) in Twigo's own tests is a whole one to start from.

## Where it lives

While you write it, `~/.config/twigo/extensions/<name>/`, or under `$XDG_CONFIG_HOME/twigo` where that is set.
A folder that is there is in use, and Twigo follows its files, so a save shows at once.

| File                   | What                                                                                          |
| ---------------------- | --------------------------------------------------------------------------------------------- |
| `extension.yaml`       | What the extension says                                                                       |
| `icon.svg`             | Its logo, optional; drawn as a picture, so nothing in it runs or loads                        |
| `examples/<name>.yaml` | Objects to check it against, optional ([Examples and the checker](#examples-and-the-checker)) |
| `expected/<name>.yaml` | What it says of each of them, written by the checker                                          |

The folder's name is the extension's name.
A folder whose name begins with a dot is passed over.

A folder with the name of an extension installed from the store takes its place while it is there, which is how you try a change to one.

The palette's "Extensions" opens the page of what is installed and what the store offers, and for a file Twigo cannot use it says why and where.
[Offering it in the store](#offering-it-in-the-store) is how yours comes to others.

## The file

An editor completes `extension.yaml` and checks its shape from [a JSON Schema](extension.schema.json) with this first line:

```yaml
# yaml-language-server: $schema=https://raw.githubusercontent.com/twigo/twigo/main/docs/extension.schema.json
```

Twigo holds the file to more than the schema can say ([What is checked, and when](#what-is-checked-and-when)), and a field the schema does not have is an error, not a warning.

```yaml
title: Cluster API
version: 0.1.0
twigo: ">=0.1"
homepage: https://cluster-api.sigs.k8s.io
summary: Whether each cluster's control plane and workers are available, and what holds it back.
kinds: []
```

| Field      | What                                                                                                                    |
| ---------- | ----------------------------------------------------------------------------------------------------------------------- |
| `title`    | The product's name as it writes it                                                                                      |
| `version`  | The extension's own version, by [semver](https://semver.org)                                                            |
| `twigo`    | The lowest Twigo it was written for, always as `>=`; an older Twigo says which one it needs instead of reading the rest |
| `summary`  | One sentence: what the person sees with it                                                                              |
| `homepage` | The product's site by `https://`, optional                                                                              |
| `kinds`    | What it says of each kind                                                                                               |

## A kind

```yaml
kinds:
  - group: cluster.x-k8s.io
    kind: Cluster
    resource: clusters
    versions: [v1beta2]
    place: { group: Cluster API, title: Clusters }
    health: "${cells.Available == 'True' ? 'healthy' : 'pending'}"
```

| Field                       | What                                                                                                                                                                 |
| --------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `group`, `kind`, `resource` | The kind it speaks of: APIVERSION without its version, KIND and NAME of `kubectl api-resources`; the core group is `""`                                              |
| `versions`                  | The served versions its expressions were written for; of another one Twigo keeps its place and what it owns, and shows the rest as of any kind, and the page says so |
| `place`                     | Its row in the side bar: the caption it stands under and its title                                                                                                   |
| `health`                    | The health of a list's row ([Health](#health))                                                                                                                       |
| `conditions`                | Which of its conditions are no news, and which are bad news while True ([Conditions](#conditions))                                                                   |
| `reads`                     | Other objects the page needs ([Reads](#reads))                                                                                                                       |
| `owns`                      | The kinds whose objects its controller makes ([Owns](#owns))                                                                                                         |
| `variables`                 | Values that the page's expressions share ([Variables](#variables))                                                                                                   |
| `overview`                  | What the object's page says ([The page](#the-page))                                                                                                                  |
| `actions`                   | What a person can do with an object ([Actions](#actions))                                                                                                            |

All but the first four are optional.

An extension can speak of a kind that Twigo or another extension already describes, as a service mesh adds a line to Pods.
What it lists is added: vitals, findings, sections, conditions.
What has one answer is Twigo's where Twigo has one, and otherwise the first extension's by name: the place, the health and the sentence.

No extension sees or writes a Secret: one that names Secrets, as a kind, in `reads` or in a `create`, is refused.
[`owns`](#owns) may name them, since it shows an extension nothing.

## Expressions

Every computed value is written `${…}`; a map's keys are written out.
A string that is one `${…}` takes the expression's own type; in any other string each `${…}` is replaced with its text.
A text that holds `${` itself is written as an expression of its own: `${'${HOME}'}`.

```yaml
label: Workers
value: "${vars.workers.size()}" # a number
note: "of ${string(vars.wanted)}" # text
```

An expression sees these names:

| Name      | Where                     | What                                                                                                  |
| --------- | ------------------------- | ----------------------------------------------------------------------------------------------------- |
| `cells`   | `health`                  | The row's cells as the server prints them, by the column's name                                       |
| `object`  | the page and actions      | The object                                                                                            |
| `lists`   | the page and actions      | What [`reads`](#reads) found, by name; a [`follow`](#how-it-ends) sees none                           |
| `vars`    | the page and actions      | The [variables](#variables)                                                                           |
| `now`     | the page and actions      | The time, as a CEL timestamp; a page that uses it is computed again each minute, a plan keeps its own |
| `item`    | beside an `each`          | The element                                                                                           |
| `inputs`  | an action                 | What the person filled in, by the input's name; an input sees those before it, and `when` sees none   |
| `user`    | an action, but its `when` | The person as the API server knows them: `username` and `groups`                                      |
| `created` | the `follow` of a create  | The new object as it is then                                                                          |

The language is CEL with optional values (`object.?status.phase.orValue('')`) and the extension libraries `strings`, `lists`, `encoders`, `math`, `sets` and two-variable comprehensions.
A map has no order, so a list made from one, such as of an object's labels, is sorted (`.sort()`) before it is shown.

In every list of the page an entry can carry two more fields:

- `when`: the entry is there only where it is true.
- `each`: the entry is repeated for each element of a list, which its other fields see as `item`; `when` is asked of each.

```yaml
findings:
  - each: "${object.?status.conditions.orValue([])}"
    when: "${item.type == 'TopologyReconciled' && item.status == 'False'}"
    tone: warning
    title: The topology is not applied
    message: "${item.message}"
    explains: ["${item.type}"]
```

### What is checked, and when

As the file is read, Twigo checks its shape, that each expression parses, and that it names only what it can see: the names above, a variable the kind has, a list it reads.
A file with a fault is not used at all, and the "Extensions" page says the fault and its place.

What an expression finds in an object is known only then.
Those that fail are one warning on the object's page, a line each with the place in the file and the error, and the rest of the page stays: a finding without a `message` that failed is still a finding.
A row whose `health` fails has none, and the list says how many do and why, as a Tree tab does of the objects in its tree.

A page's expressions have 100 ms of the processor's time together, so do an action's each time it is asked about, and a row's `health` 5 ms, and one expression may take 100,000 steps of `map`, `filter` and the like.
Past that they stop, and the rule is not asked again for that list or Tree tab.
The time is looked at between expressions and between such steps, so one call over a very long text or list runs to its end.

## Health

`health` is one of `failing`, `pending`, `healthy` and `finished`.
With it the list gets the Health column, its order from the worst and its counts, and a Tree tab shows it on each owned object of the kind.

It sees only `cells`, because Twigo keeps lists as the server prints them and not as whole objects.
`kubectl get <resource> -o wide` prints the same columns.
A cell has its column's type, which `additionalPrinterColumns` of the CRD names: a number for `integer` and `number`, a bool for `boolean`, a text for `string`, so `cells.Replicas == 3` and `cells.Available == 'True'`.
Two of different types are never equal, which is no fault, so the rule is then wrong for every row without a word.
An empty cell is `null`, and the columns that print an age are left out.
Of two columns with one name the first counts.

## Conditions

An object's conditions are on its page without a word from the extension: True is good news, and False is a warning.

```yaml
conditions:
  states: [RollingOut, ScalingUp, ScalingDown]
  badWhenTrue: [Remediating]
```

`states` are the types that tell a state, so neither status is news; of `badWhenTrue` True is the bad news.

## Reads

```yaml
reads:
  deployments: { group: cluster.x-k8s.io, version: v1beta2, resource: machinedeployments }
```

Each is a list of the object's namespace, or of all of them for an object that has none, which the page's expressions see as `lists.deployments`.
A resource that is not namespaced is read whole with `namespaced: false`.
Twigo reads them with the person's own rights while the page is open and follows their changes.
One that cannot be read is an empty list, and a warning on the page says why.
The page holds every object it reads while it is open, so read a kind that a namespace has few of.

## Owns

```yaml
owns:
  - { group: cluster.x-k8s.io, kind: MachineDeployment }
  - { group: "", kind: Secret }
```

The kinds whose objects the controller of this kind makes, each by its group and its kind: the cluster says at what version, under what resource and in what scope it serves them.
An object of one of them whose owner references name this one stands under it in its Tree tab, and so does what that object owns in turn, at every depth, each with the health its own kind's list shows.
The plan that deletes this one lists it under With it go, unless another of its owners stays, and what it owns in turn.
It holds for every served version of the kind, as `place` does.
It adds to what Twigo knows the kind owns, and to what other extensions say.

Of a custom kind that no extension gives `owns`, Twigo does not know what its objects own: their Tree tab and the plan that deletes them say so.
Write `owns: []` for a kind whose controller makes nothing.

A kind the cluster does not serve is passed over, since no object of it can exist.
A namespaced object owns only in its namespace, so a cluster-scoped kind is passed over for it, while a cluster-scoped one owns objects of every namespace.
Twigo reads them with the person's own rights, as a list does where their list has a Health and else their metadata alone, as it does for Secrets, and says which kinds it cannot read.
A scale to zero and a rollout list only the pods that Kubernetes' own controllers make.

## Variables

```yaml
variables:
  workers: "${lists.deployments.filter(d, d.spec.clusterName == object.metadata.name)}"
  behind: "${vars.workers.filter(d, d.?status.availableReplicas.orValue(0) < d.spec.replicas)}"
```

They may use each other in any order; a circle among them is a fault of the file.
A name is of Latin letters, digits and `_`, begins with no digit, and is no word of CEL's own, such as `in` or `true`.
One that fails fails only what reads it, so a guard such as `has(object.status) ? vars.phase : 'not reported yet'` does what it says.

## The page

```yaml
overview:
  sentence: "Kubernetes ${object.spec.topology.version}, ${string(vars.workers.size())} groups of workers"
  vitals:
    - { label: Control plane, value: "${object.status.controlPlane.availableReplicas}", note: available }
  findings: []
  sections:
    - title: Workers
      summary: "${string(vars.workers.size())}"
      table:
        columns: [Name, Available]
        rows:
          - each: "${vars.workers}"
            cells: ["${item.metadata.name}", "${item.?status.availableReplicas.orValue(0)}"]
```

- `sentence`: one line under the object's name that says how it stands.
- `vitals`: the few numbers beside it, each a `label`, a `value` and an optional `note`.
- `findings`: what is wrong and nothing else, each a `tone` (`warning` or `danger`), a `title`, and optionally a `detail`, a `message` quoted from the object, and the types of the conditions it `explains`, which the page then does not repeat.
  What is under way and not wrong belongs in a section.
- `sections`: each a `title`, an optional `summary` beside it, an optional `tone`, and either `fields` (a list of `label` and `value`) or a `table`.
  A table's `rows` are a list of entries with `cells`, or one expression that gives a list of rows.
  An entry can offer [actions](#from-a-tables-row) too.
  A section with no field left is not shown, while a table with no rows keeps its columns.

The object's own spec and status follow whatever the extension says.

### Values

A vital's, a field's and a cell's value is a text, a number or a bool, or one of these:

| Value                                              | Shown as                                              |
| -------------------------------------------------- | ----------------------------------------------------- |
| `{ text, tone }`                                   | A text in `neutral`, `success`, `warning` or `danger` |
| `{ time }`                                         | The age of an RFC 3339 time, with its date on hover   |
| `{ code }`                                         | Code, such as an image or an address                  |
| `{ link: { group, kind, namespace, name }, text }` | A link to an object                                   |

A link needs no version: Twigo opens the one the cluster serves.
Without a `namespace` it is in the object's own, and without a `text` it reads as the name.

An expression can give the same as a map: `${{'text': item.phase, 'tone': 'warning'}}`.

## Actions

```yaml
actions:
  - name: sync
    title: Sync
    icon: sync
    pinned: true
    when: "${!has(object.operation)}"
    inputs:
      - { name: revision, title: Revision, text: "${object.spec.revision}" }
      - { name: prune, title: Prune, flag: false }
    note: "${inputs.prune ? 'What the revision does not hold is deleted.' : ''}"
    destructive: "${inputs.prune}"
    patch:
      operation:
        initiatedBy: { username: "${user.username}" }
        sync: { revision: "${inputs.revision}", prune: "${inputs.prune}" }
    follow:
      running: "${object.?status.message.orValue('Waiting for the controller')}"
      done: "${!has(object.operation) && object.?status.phase.orValue('') == 'Synced'}"
      failed: "${object.?status.phase.orValue('') == 'Failed' ? object.status.message : ''}"
```

An action is one write that you declare and a person asks for: a `patch` of the object, or a `create` of one new object.
Twigo opens a dialog with what you ask, sends the write to the API server as a dry run, shows what would change, and writes it once the person confirms.
It always asks, and what it sends is what it showed.
It sends nothing, and says so, where the object has changed by then so that your expressions would write something else, say another `note` or be `destructive` where they were not, so that a `patch` would replace another value than it showed or be merged into a map that was not there, or so that `when` does not hold.
Any other change of the object is no hindrance, so keep a status that its controller writes often out of a `note`.
For the same reason sort (`.sort()`) what comes from a map: one that comes out in another order each time is never sent.

A person finds it in the object's row of actions, in the menu of a row of a list, in the command palette, and with `many` over the rows they marked.
The object's page offers it only while `when` holds; a list does not read the object, so it offers every action of the kind, and the dialog says why one cannot be done.
One that the person's RBAC does not allow is off in the object's row of actions, where it says why, and is left out of the other menus.
The Extensions page says what your actions can change and create, and in the store an extension that has any says that it can make changes.
A key can be bound to `k8s.extension.<extension>.<name>.<resource>.<group>`, without the last part in the core group.
That is the command for one object; an action with `many` has another for the marked rows, the same name with `.marked` at its end.

| Field         | What                                                                                                              |
| ------------- | ----------------------------------------------------------------------------------------------------------------- |
| `name`        | Its name in the kind, written as a variable's is                                                                  |
| `title`       | What the person presses, the same for every object; any phrase, since Twigo builds no sentence around it          |
| `icon`        | `sync`, `restart`, `back`, `stop`, `pause`, `resume`, `create`, `edit`, `approve`, `upgrade`, `archive` or `key`  |
| `pinned`      | The object's page has it as a button of its own, not in the menu, and a narrow bar over marked rows folds it last |
| `many`        | Several objects marked in a list can be given it at once                                                          |
| `when`        | It can be done with the object only where this is true                                                            |
| `inputs`      | What the person is asked ([Inputs](#inputs))                                                                      |
| `note`        | What the person should know and the dry run does not show, signed with your extension's title                     |
| `destructive` | It takes something away for good, so the person types the object's name; `true`, or an expression                 |
| `patch`       | What changes in the object ([What it writes](#what-it-writes))                                                    |
| `create`      | The new object ([What it writes](#what-it-writes))                                                                |
| `follow`      | How it ends ([How it ends](#how-it-ends))                                                                         |

Each has a `name`, a `title` and one of `patch` and `create`; the rest is optional.

A title that you write out, of the extension, an action, an input, an option or a table's row, has 60 characters at most, all of which show, and is not `Cancel`, which the dialog's other button says.
A character that does not show, such as one that turns the direction of the text, reads as its escape, `\u{202e}`, in the words you compute and in what the dialog says would change, and as JSON's own, `\u202e`, in the kubectl line.

An action that writes to `rbac.authorization.k8s.io`, `admissionregistration.k8s.io`, `apiextensions.k8s.io` or `apiregistration.k8s.io` asks for a typed name as a `destructive` one does, whatever you say of it: it grants rights, or has another server see and answer what the cluster is asked.

With `many` the person fills in one form and confirms once, and your expressions are computed for each object.
One whose `when` is false is left out and named, and one whose write fails leaves the others sent.
A `note` that is not the same for all is said of each object by its name.
While Twigo sends, it says how many it has changed, and the person can stop it: what the API server has is waited for, the rest is never sent, and nothing is followed.
Where it was stopped or one of them failed, the rows it is not done with stay marked: those it left out or did not come to, and those whose write or whose follow failed.

Actions are for a person: an agent's answer has none of them.

### Inputs

An input's kind is the one of these fields that it has, and its value there is the default:

| Kind      | The person               | `inputs.<name>` is   | Default                                                        |
| --------- | ------------------------ | -------------------- | -------------------------------------------------------------- |
| `text`    | Writes a text            | A text               | A text, which may be empty                                     |
| `flag`    | Turns it on or off       | A bool               | A bool                                                         |
| `choice`  | Chooses one of `options` | The option's `value` | `default`, an option's `value`; without it they have to choose |
| `choices` | Chooses any of `options` | A list of `value`s   | `default`, a list of them, and without it none                 |

```yaml
inputs:
  - name: scope
    title: Objects
    choice:
      options: [{ value: all, text: All }, { value: some, text: Choose }]
      default: all
  - name: objects
    title: Which
    when: "${inputs.scope == 'some'}"
    required: true
    choices:
      options: "${object.status.resources.map(r, {'value': r.name, 'text': r.name, 'detail': r.kind})}"
```

An option has a `value` of any type but `null`, a `text`, and optionally a `detail` beside it.
`options` are a list, whose entries can carry `each` and `when`, or one expression that gives it, and there are 5,000 at most.

- One the person has not touched has its default, computed for each object.
- One whose `when` is false is not asked and has its default.
- `required` holds the action back while a `text` or `choices` is empty.
- With several objects, one whose options differ between them is not asked and has its default.

Write `text: "yes"` with the quotes, since YAML reads a bare `yes`, `no`, `on`, `off` and `y` as a bool.

### What it writes

A `patch` is a [JSON merge patch](https://www.rfc-editor.org/rfc/rfc7386), as `kubectl patch --type=merge` sends it: a field is set, `null` removes one, a map is merged and a list is replaced whole.
It never holds `apiVersion` or `kind`, and of `metadata` only `labels` and `annotations`.
`status` stands in a patch alone, and goes to the `/status` subresource where the cluster serves one for the kind.
A patch that can change nothing, such as an empty one, is a fault.

A `create` has its `apiVersion` and `kind` written out, so that a person who reads the file knows what the extension makes.
Its `metadata` has a `name` or a `generateName`, and besides them only `namespace`, `labels`, `annotations`, `finalizers` and `ownerReferences`; one expression can give it whole.
A name or a namespace that comes out empty is left out.
Without a `namespace` it is in the object's own; the question names the one it goes to where that is another.
Of a cluster-scoped kind a `namespace` is left out.

The API server is asked to refuse a field it does not know, so a misspelt one fails in the dry run and is not dropped.
A number stays a number, and a value that is one `${…}` takes the expression's type.

### How it ends

Without `follow` an action is done as the API server takes the write.
With it Twigo follows the object, or the new one, until `done` is true or `failed` is not empty, and meanwhile says the action's title and the object, and after them what `running` gives, as it says `failed`.
It has no time limit, since only you know how long it takes; the person can stop following, which leaves what was sent.

It sees no `lists`, which stay as they were when the dialog opened, so one that waited for a list to change would never end.
The first look is at the object as the write left it, so `done` must be false until the controller has done its work: ask for a sign of this run, and not for a state that may be left from the one before.
In the follow of a `create`, `created` is the new object and `object` stays as it was when the write went out.
An object that is deleted meanwhile ends it as a failure.

### From a table's row

```yaml
table:
  columns: [Revision]
  rows:
    - each: "${object.status.history}"
      cells: ["${item.revision}"]
      actions:
        - { action: sync, title: Sync to This, inputs: { revision: "${item.revision}" } }
```

A row's entry names an action of the same kind by its `name`, with a `title` of its own where the action's does not fit, and fills in some of its inputs, which the person may still change.
It is there while the action's `when` holds, and can carry a `when` and an `each` of its own.
`rows` given by one expression offer none.

## Examples and the checker

`examples/<name>.yaml` is what Twigo would have in hand for one object:

```yaml
object: {} # as `kubectl get -o yaml` prints it
cells: {} # its row's cells, for `health`
lists: {} # what each of `reads` found
now: 2026-12-26T12:00:00Z # for a page or an action that uses `now`
user: { username: ann, groups: [] } # for an action that uses `user`
actions: { sync: { revision: main } } # what the person fills in, for an action whose defaults are not enough
```

Take them from a live cluster: a field guessed from a type is often not there.
A cell is written with its column's type: `Available: "True"` in quotes for a text, since YAML reads a bare `True` as a bool, and `Replicas: 3` for a number.
The API server's own answer shows the types; beside a running `kubectl proxy`:

```sh
curl -H 'Accept: application/json;as=Table;v=v1;g=meta.k8s.io' http://127.0.0.1:8001/apis/<group>/<version>/<resource>
```

`cargo run -p twigo-extension -- check <folder>` evaluates the extension over each and compares what it says with `expected/<name>.yaml`; `--update` writes those files.
Of each action that can be done with the object they hold what it asks and what it writes.
It fails on a fault of the file, on an expression that fails, on an action that comes out another way when it is evaluated again, on a difference, on a kind with a `health` or an `overview` that no example is of, and on an action that can be done with no example's object.
It does not evaluate a `follow`, which needs the object as the controller leaves it.

## Offering it in the store

The store is the public repository [twigo/extensions](https://github.com/twigo/extensions), a folder for each extension; a pull request there adds yours.

- The examples are public, so record them from a cluster made for it, with no name, address or key of a real one.
- `version` grows with every change of `extension.yaml` or `icon.svg`, since a new version is what Twigo offers as an update.
- Before the extension is installed the Extensions page shows it over the person's own objects, and over your examples where their cluster has none: of the first kind with a `place`, the worst by `health` first.

`cargo run -p twigo-extension -- index <root>` checks every folder in `<root>` and prints the index, the one document that Twigo reads; `--after <index.json>` compares the versions with a published one's.
