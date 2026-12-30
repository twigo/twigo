# Writing an extension

An extension tells Twigo about the kinds of one product: where they stand in the side bar, how their objects are doing, and what an object's page says first.
It is a folder of declarations.
Where a fact has to be computed, it is a [CEL](https://cel.dev) expression that Twigo evaluates over what it has already read.
An extension runs no code, reads nothing by itself and changes nothing in a cluster.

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

All but the first four are optional.

An extension can speak of a kind that Twigo or another extension already describes, as a service mesh adds a line to Pods.
What it lists is added: vitals, findings, sections, conditions.
What has one answer is Twigo's where Twigo has one, and otherwise the first extension's by name: the place, the health and the sentence.

No extension sees a Secret: one that names Secrets, as a kind or in `reads`, is refused.
[`owns`](#owns) may name them, since it shows an extension nothing.

## Expressions

Every computed value is written `${…}`.
A string that is one `${…}` takes the expression's own type; in any other string each `${…}` is replaced with its text.
A text that holds `${` itself is written as an expression of its own: `${'${HOME}'}`.

```yaml
label: Workers
value: "${vars.workers.size()}" # a number
note: "of ${string(vars.wanted)}" # text
```

An expression sees these names:

| Name     | Where            | What                                                                            |
| -------- | ---------------- | ------------------------------------------------------------------------------- |
| `cells`  | `health`         | The row's cells as the server prints them, by the column's name                 |
| `object` | the page         | The object                                                                      |
| `lists`  | the page         | What [`reads`](#reads) found, by name                                           |
| `vars`   | the page         | The [variables](#variables)                                                     |
| `now`    | the page         | The time, as a CEL timestamp; a page that uses it is computed again each minute |
| `item`   | beside an `each` | The element                                                                     |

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

A page's expressions have 100 ms of the processor's time together and a row's `health` 5 ms, and one expression may take 100,000 steps of `map`, `filter` and the like.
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

## Examples and the checker

`examples/<name>.yaml` is what Twigo would have in hand for one object:

```yaml
object: {} # as `kubectl get -o yaml` prints it
cells: {} # its row's cells, for `health`
lists: {} # what each of `reads` found
now: 2026-12-26T12:00:00Z # for a page that uses `now`
```

Take them from a live cluster: a field guessed from a type is often not there.
A cell is written with its column's type: `Available: "True"` in quotes for a text, since YAML reads a bare `True` as a bool, and `Replicas: 3` for a number.
The API server's own answer shows the types; beside a running `kubectl proxy`:

```sh
curl -H 'Accept: application/json;as=Table;v=v1;g=meta.k8s.io' http://127.0.0.1:8001/apis/<group>/<version>/<resource>
```

`cargo run -p twigo-extension -- check <folder>` evaluates the extension over each and compares what it says with `expected/<name>.yaml`; `--update` writes those files.
It fails on a fault of the file, on an expression that fails, on a difference, and on a kind with a `health` or an `overview` that no example is of.

## Offering it in the store

The store is the public repository [twigo/extensions](https://github.com/twigo/extensions), a folder for each extension; a pull request there adds yours.

- The examples are public, so record them from a cluster made for it, with no name, address or key of a real one.
- `version` grows with every change of `extension.yaml` or `icon.svg`, since a new version is what Twigo offers as an update.
- Before the extension is installed the Extensions page shows it over the person's own objects, and over your examples where their cluster has none: of the first kind with a `place`, the worst by `health` first.

`cargo run -p twigo-extension -- index <root>` checks every folder in `<root>` and prints the index, the one document that Twigo reads; `--after <index.json>` compares the versions with a published one's.
