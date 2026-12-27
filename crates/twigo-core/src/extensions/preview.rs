//! What an extension would show (ARCHITECTURE 5.3): the first few objects of its main kind, the
//! first that it gives a place, the worst first, each described as its page would be with the
//! extension in use; or, where no cluster at hand gives one, its examples of that kind.

use std::sync::Arc;

use futures::future::try_join_all;
use jiff::Timestamp;
use serde_json::Value;
use twigo_cache::decode::{Decode, Page};
use twigo_cache::object::{Object, ObjectDecoder};
use twigo_cache::once;
use twigo_cache::request::{Collection, Format, Selectors};
use twigo_cache::table::{Cell, Column, ColumnKind};
use twigo_cache::view::told_health;
use twigo_describe::{Fact, Found, Input, Printed};
use twigo_extension::index::{Entry, Example};
use twigo_extension::{Extension, Extensions, Kind};
use twigo_ipc::{
    EventList, ExtensionPreview, IpcError, PreviewCounts, PreviewExtension, PreviewOf, PreviewRow,
    RowHealth,
};
use twigo_kinds::{Resource, Scope, group_version, segment};
use twigo_kube::client::Clients;

use super::{UserExtensions, not_found};
use crate::{Core, Pool, objects};

/// How many objects are read, of all namespaces or of each one asked for.
const PAGE: u32 = 100;

/// How many of them are described.
const ROWS: usize = 6;

/// An extension to preview, and the entry whose examples came with it, none for a folder of the
/// person's.
type Previewed = (Arc<Extension>, Option<Arc<Entry>>);

impl UserExtensions {
    /// The extension of `name` that the store offers, or where it offers none the installed one;
    /// none where this Twigo cannot read it.
    fn previewed(&self, name: &str) -> Result<Option<Previewed>, IpcError> {
        let held = self.held();
        if let Some(offer) = held.offered.as_ref().and_then(|offered| offered.get(name)) {
            let entry = Arc::clone(&offer.entry);
            return Ok(Some((Arc::clone(&offer.extension), Some(entry))));
        }
        let theirs = held
            .folders
            .get(name)
            .and_then(|folder| folder.taken.as_ref());
        let (given, entry) = match theirs {
            Some(given) => (given, None),
            None => {
                let installed = held
                    .installed
                    .get(name)
                    .ok_or_else(|| not_found(format!("there is no extension named {name}")))?;
                (&installed.given, Some(&installed.entry))
            }
        };
        let extension = given.as_ref().ok().cloned();
        Ok(extension.map(|extension| (extension, entry.cloned())))
    }

    /// The set in use with `extension` in it, in place of one of its name.
    fn with(&self, extension: &Arc<Extension>) -> Extensions {
        let current = self.current();
        let others = current.iter().filter(|held| held.name != extension.name);
        Extensions::new(others.chain([extension]).cloned())
    }
}

impl Core {
    /// What the extension that `request` names would show of its main kind: of the objects where
    /// `request` says they are, or else of its examples; none where it gives no kind a place, or
    /// there is neither.
    pub async fn extension_preview(
        &self,
        request: PreviewExtension,
    ) -> Result<Option<ExtensionPreview>, IpcError> {
        let PreviewExtension { name, of } = request;
        let Some((extension, entry)) = self.extensions.previewed(&name)? else {
            return Ok(None);
        };
        let placed = extension.kinds.iter().find(|kind| kind.place.is_some());
        let Some(kind) = placed.cloned() else {
            return Ok(None);
        };
        if let Some(of) = of {
            let set = self.extensions.with(&extension);
            match self.preview_of_objects(set, &kind, of).await {
                Ok(Some(preview)) => return Ok(Some(preview)),
                Ok(None) => {}
                Err(error) => {
                    tracing::debug!(code = %error.code, "could not read the objects of a preview");
                }
            }
        }
        let Some(entry) = entry else {
            return Ok(None);
        };
        Ok(twigo_panic::blocking(move || of_examples(extension, &kind, &entry.examples)).await)
    }

    /// The preview of the objects at `of`, none where there is none, read with the credential the
    /// context's provider keeps, since nobody asked for a plugin's run.
    async fn preview_of_objects(
        &self,
        set: Extensions,
        kind: &Kind,
        of: PreviewOf,
    ) -> Result<Option<ExtensionPreview>, IpcError> {
        let context = self.context(&of.space)?;
        let clients = self
            .clients(&context)
            .await
            .map_err(|error| IpcError::from(&error))?
            .kept();
        let rule = kind.health.clone().filter(|_| kind.speaks(&of.gvr.version));
        let resource = Resource::new(of.gvr, of.namespaced);
        resource.check()?;
        let scopes = if resource.namespaced && !of.namespaces.is_empty() {
            let each = of.namespaces.into_iter().map(|namespace| {
                segment(&namespace)?;
                Ok::<_, IpcError>(Scope::Namespace(namespace))
            });
            each.collect::<Result<_, _>>()?
        } else {
            vec![Scope::Cluster]
        };
        let pages = scopes
            .iter()
            .map(|scope| first_page(&clients, resource.path(scope)));
        let pages = try_join_all(pages).await?;

        let total: usize = pages
            .iter()
            .map(|(page, _)| {
                let remaining = page.remaining.and_then(|left| usize::try_from(left).ok());
                page.items.len() + remaining.unwrap_or(0)
            })
            .sum();
        if total == 0 {
            return Ok(None);
        }
        let whole = pages.iter().all(|(page, _)| page.continue_token.is_none());
        let (counts, first, needs, set) = twigo_panic::blocking(move || {
            // The pages of one resource have the same columns.
            let columns = pages
                .iter()
                .map(|(_, columns)| columns)
                .find(|columns| !columns.is_empty())
                .cloned()
                .unwrap_or_default();
            let read: Vec<Object> = pages.into_iter().flat_map(|(page, _)| page.items).collect();
            let healths = match &rule {
                Some(rule) => {
                    let cells = read.iter().map(|object| &*object.cells);
                    told_health(rule, &columns, cells)
                }
                None => vec![None; read.len()],
            };
            let counts = counted(healths.iter().copied());
            let mut read: Vec<_> = healths.into_iter().zip(read).collect();
            read.sort_by(|(one, a), (other, b)| {
                let a = (rank(*one), &a.meta.namespace, &a.meta.name);
                a.cmp(&(rank(*other), &b.meta.namespace, &b.meta.name))
            });
            let first: Vec<(Option<RowHealth>, Value, Vec<Printed>)> = read
                .into_iter()
                .take(ROWS)
                .filter_map(|(health, object)| {
                    let json = serde_json::from_str(object.json.get()).ok()?;
                    Some((health, json, objects::printed(&columns, &object.cells)))
                })
                .collect();
            let mut needs = Vec::new();
            for (_, object, _) in &first {
                for need in twigo_describe::needs(object, &set) {
                    if !needs.contains(&need) {
                        needs.push(need);
                    }
                }
            }
            (counts, first, needs, set)
        })
        .await;

        let read = objects::read_needs(&clients, needs, &Pool).await;
        let rows = twigo_panic::blocking(move || {
            let facts: Vec<Fact> = read
                .into_iter()
                .map(|(need, read)| objects::fact(need, read, |_| {}))
                .collect();
            let now = Timestamp::now();
            first
                .iter()
                .map(|(health, object, printed)| row(&set, object, printed, &facts, *health, now))
                .collect()
        })
        .await;
        Ok(Some(ExtensionPreview {
            yours: true,
            total: u32::try_from(total).unwrap_or(u32::MAX),
            counts: whole.then_some(counts),
            rows,
        }))
    }
}

/// The first page of the collection at `path`, each object whole beside the cells the server
/// prints for it, and those cells' columns.
async fn first_page(
    clients: &Clients,
    path: String,
) -> Result<(Page<Object>, Arc<[Column]>), IpcError> {
    let collection = Collection {
        path: &path,
        format: Format::Object,
        selectors: Selectors::NONE,
    };
    let mut decoder = ObjectDecoder::new();
    let page = once::page_in(clients, &collection, &mut decoder, PAGE, None, &Pool).await?;
    let columns = decoder.columns().cloned().unwrap_or_default();
    Ok((page, columns))
}

/// The preview of the examples of `kind`, each at its own time and with what its `lists` hold
/// as what was read; none where there is none of the kind.
fn of_examples(
    extension: Arc<Extension>,
    kind: &Kind,
    examples: &[Example],
) -> Option<ExtensionPreview> {
    let alone = Extensions::new([extension]);
    let mut examples: Vec<(Option<RowHealth>, &Example)> = examples
        .iter()
        .filter(|example| {
            let (group, _) = group_version(&example.object);
            group == kind.group && example.object["kind"] == *kind.kind
        })
        .map(|example| (health(kind, example), example))
        .collect();
    if examples.is_empty() {
        return None;
    }
    let total = u32::try_from(examples.len()).unwrap_or(u32::MAX);
    let counts = counted(examples.iter().map(|(health, _)| *health));
    examples.sort_by_key(|(health, example)| {
        let metadata = &example.object["metadata"];
        let namespace = metadata["namespace"].as_str();
        (rank(*health), namespace, metadata["name"].as_str())
    });
    let rows = examples.into_iter().take(ROWS).map(|(health, example)| {
        let facts: Vec<Fact> = kind
            .reads
            .iter()
            .map(|read| {
                let listed = example.lists.get(&read.name).cloned().unwrap_or_default();
                Fact {
                    need: twigo_describe::read_need(read, &example.object),
                    found: Found::Listed {
                        objects: Arc::new(objects::by_name(listed)),
                    },
                }
            })
            .collect();
        let (columns, cells) = table(example);
        let printed = objects::printed(&columns, &cells);
        let now = example.now.unwrap_or_else(Timestamp::now);
        row(&alone, &example.object, &printed, &facts, health, now)
    });
    Some(ExtensionPreview {
        yours: false,
        total,
        counts: Some(counts),
        rows: rows.collect(),
    })
}

fn health(kind: &Kind, example: &Example) -> Option<RowHealth> {
    let (_, version) = group_version(&example.object);
    let rule = kind.health.as_ref().filter(|_| kind.speaks(version))?;
    let cells = example.cells.iter();
    rule.of(cells.map(|(column, cell)| (column.as_str(), cell)))
        .ok()
}

/// An example's cells as a row of the server's table, its name and age columns typed as the
/// server types them.
fn table(example: &Example) -> (Vec<Column>, Vec<Cell>) {
    let columns = example.cells.iter().map(|(name, cell)| {
        let column = Column {
            name: name.as_str().into(),
            kind: if name == "Age" {
                ColumnKind::Age
            } else {
                ColumnKind::String
            },
            format: if name == "Name" { "name" } else { "" }.into(),
            priority: 0,
            prints_duration: false,
        };
        let cell = serde_json::from_value(cell.clone()).unwrap_or(Cell::Null);
        (column, cell)
    });
    columns.unzip()
}

/// The object's page as it would be with the extensions of `set`, with no events.
fn row(
    set: &Extensions,
    object: &Value,
    printed: &[Printed],
    facts: &[Fact],
    health: Option<RowHealth>,
    now: Timestamp,
) -> PreviewRow {
    let overview = objects::overview(Input {
        object,
        printed,
        events: &EventList::default(),
        facts,
        pods: &[],
        pods_unread: None,
        extensions: set,
        now,
        agent: false,
    });
    let text = |field: &str| object["metadata"][field].as_str().map(str::to_owned);
    PreviewRow {
        namespace: text("namespace"),
        name: text("name").unwrap_or_default(),
        health,
        overview,
    }
}

fn counted(healths: impl Iterator<Item = Option<RowHealth>>) -> PreviewCounts {
    let mut counts = PreviewCounts {
        failing: 0,
        pending: 0,
    };
    for health in healths {
        match health {
            Some(RowHealth::Failing) => counts.failing += 1,
            Some(RowHealth::Pending) => counts.pending += 1,
            _ => {}
        }
    }
    counts
}

/// Failing first, then pending, then the rest.
fn rank(health: Option<RowHealth>) -> u8 {
    match health {
        Some(RowHealth::Failing) => 0,
        Some(RowHealth::Pending) => 1,
        _ => 2,
    }
}
