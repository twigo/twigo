//! A list of Secrets as an agent reads it: each object masked as an agent
//! reads a Secret, read in pages small enough that the list stops reading
//! soon after the cap keeps no more of its rows, where a page holds whole
//! Secrets, a Helm release's of up to 1 MiB among them.

use std::sync::Arc;

use serde_json::Value;
use twigo_cache::decode::Decode;
use twigo_cache::object::{Object, ObjectDecoder};
use twigo_cache::once::{self, Jobs};
use twigo_cache::request::{Collection, Format};
use twigo_cache::table::Column;
use twigo_ipc::IpcError;
use twigo_ipc::mcp::{Header, ListResult};

use super::cap::{self, Fit, Measured};
use super::{Agent, Listing, Noted, limited, narrowing, parsed, row_of, shown, with};

/// How many Secrets a list asks for in one page: it reads at most a page
/// past the last row the cap keeps, where that row ends a page and the next
/// page's first does not fit.
const PAGE: usize = 50;

impl Agent {
    /// The first `listing.limit` Secrets of its scopes, one after another, in
    /// a list of `kind` that starts with `header`, read until the cap keeps
    /// no more: its rows the same as all of them would cut to, and its
    /// `truncated` the cap's, or else the limit's as [`Agent::items`] reads
    /// it.
    pub(super) async fn listed_secrets(
        &self,
        listing: &Listing<'_>,
        header: Header,
        kind: String,
        noted: &mut Noted,
    ) -> Result<Value, IpcError> {
        let narrow_with = narrowing(listing.resource.namespaced);
        let mut fitting = Fitting::Frame(header, kind);
        let mut decoder = ObjectDecoder::new();
        let mut scoped = self.weighed(listing, Format::Object)?.into_iter();
        let mut read = 0;
        let cut = 'read: {
            while let Some((path, clients)) = scoped.next() {
                let collection = Collection {
                    path: &path,
                    format: Format::Object,
                    selectors: listing.selectors,
                };
                let mut token: Option<Box<str>> = None;
                loop {
                    let left = listing.limit - read;
                    let asked = left.min(PAGE) as u32;
                    let token_now = token.as_deref();
                    let page =
                        once::page_in(&clients, &collection, &mut decoder, asked, token_now, self)
                            .await?;
                    let more = page.continue_token.is_some() || page.items.len() > left;
                    let objects: Vec<Object> = page.items.into_iter().take(left).collect();
                    read += objects.len();
                    let columns = columns(&decoder);
                    let (mut fit, rows) = self.fit(fitting, columns, narrow_with, objects).await;
                    if rows?.into_iter().any(|row| !fit.holds(row)) {
                        return end(fit, noted);
                    }
                    fitting = Fitting::Fit(fit);
                    if read == listing.limit {
                        break 'read more
                            || self
                                .hold_any::<ObjectDecoder>(scoped, listing, Format::Object)
                                .await?;
                    }
                    match page.continue_token {
                        Some(next) => token = Some(next),
                        None => break,
                    }
                }
            }
            false
        };
        let columns = columns(&decoder);
        let (mut fit, _) = self.fit(fitting, columns, narrow_with, Vec::new()).await;
        fit.limited(cut.then(|| limited(listing.limit, narrow_with)));
        end(fit, noted)
    }

    /// `objects` as the rows the cap takes, masked and measured as this
    /// client's job, and the cap's fit of them, which the first page makes of
    /// the list's frame and its `columns`, cut where `narrow_with` or `limit`
    /// narrow it.
    async fn fit(
        &self,
        fitting: Fitting,
        columns: Arc<[Column]>,
        narrow_with: &'static [&'static str],
        objects: Vec<Object>,
    ) -> (Fit, Result<Vec<Measured>, IpcError>) {
        self.run(move || {
            let shown = shown(&columns);
            let fit = match fitting {
                Fitting::Fit(fit) => fit,
                Fitting::Frame(header, kind) => {
                    let frame = ListResult {
                        header,
                        kind,
                        columns: shown
                            .iter()
                            .map(|&index| columns[index].name.to_string())
                            .collect(),
                        rows: Vec::new(),
                        truncated: None,
                    };
                    Fit::first(frame, "rows", &[narrow_with, &["limit"]].concat())
                }
            };
            let rows = objects
                .into_iter()
                .map(|object| row(object, &shown))
                .collect();
            (fit, rows)
        })
        .await
    }
}

/// The cap's fit of a list of Secrets once its first page came, and until
/// then the header and kind it makes it of.
enum Fitting {
    Frame(Header, String),
    Fit(Fit),
}

/// A Secret's row, its object as an agent reads a Secret, masked and
/// measured as the cap takes it, counting the masks of its values.
fn row(object: Object, shown: &[usize]) -> Result<Measured, IpcError> {
    let Object { meta, json, cells } = object;
    let secret = twigo_redact::for_agent(parsed(json.get())?);
    let masks = twigo_redact::masks(&secret);
    let row = with(row_of(&meta, &cells, shown), "object", secret);
    Ok(cap::measured(row).counting(masks))
}

fn columns(decoder: &ObjectDecoder) -> Arc<[Column]> {
    decoder.columns().cloned().unwrap_or_else(|| Arc::from([]))
}

/// The list the cap keeps, with the masks it holds noted for the call's
/// audit line.
fn end(fit: Fit, noted: &mut Noted) -> Result<Value, IpcError> {
    let mut masked = 0;
    let listed = fit.end(&mut masked)?;
    noted.masked += masked;
    Ok(listed)
}
