//! OpenAPI v3 (ARCHITECTURE 3.6): the document of one group/version, fetched
//! when something first needs it and kept on disk ([`load`]), then parsed
//! into the [`Document`] that `twigo-apply` reads.
//!
//! # What the hash covers
//!
//! `GET /openapi/v3` lists each group/version with a `serverRelativeURL` that
//! ends in `?hash=`. The hash is the document's ETag: the upper-case hex
//! SHA-512 of the JSON the server serves for it ([`computeETag`], over the
//! bytes `jsonCache` marshals, [`newOpenAPIV3Group`]). The protobuf form is
//! made from that JSON and carries its ETag, so the hash names the JSON
//! whichever form is asked for. A request that carries another hash is
//! redirected to the current one, and only a request that carries the
//! current one is answered with `Cache-Control: public, immutable`
//! ([`HandleGroupVersion`]).
//!
//! So the bytes under a URL with its hash are the one document that hash
//! names, however long ago they were stored and from whichever cluster: a
//! document that changed has another hash, hence another URL, and two
//! clusters share a file only when their documents are byte for byte the
//! same. That holds for every document the API server lists, as the
//! aggregator serves the index by merging those of the services behind it
//! and answers a document by passing the request, `?hash=` included, to the
//! service that listed it ([`getOpenAPIV3Root`], [`handleGroupVersion`]); a
//! service without OpenAPI v3 is converted from v2 and served by a handler of
//! the same kind ([`updateAPIServiceSpecLocked`]).
//!
//! Twigo does not take the server's word for it: a document is stored only
//! when its bytes hash to the hash in its URL, and a stored one is used only
//! when they still do, so a server that answers something else under a hash,
//! or a file that was damaged, is never used.
//!
//! The index changes whenever a document does, so it is asked for on each
//! [`load`] and never kept: a CRD's change gives its group a new
//! hash, and the next load sees it.
//!
//! [`computeETag`]: https://github.com/kubernetes/kube-openapi/blob/d427ff9ee9ad05f5da435abbb7c5929cb713ac56/pkg/handler3/handler.go#L121-L126
//! [`newOpenAPIV3Group`]: https://github.com/kubernetes/kube-openapi/blob/d427ff9ee9ad05f5da435abbb7c5929cb713ac56/pkg/handler3/handler.go#L82-L105
//! [`HandleGroupVersion`]: https://github.com/kubernetes/kube-openapi/blob/d427ff9ee9ad05f5da435abbb7c5929cb713ac56/pkg/handler3/handler.go#L223-L289
//! [`getOpenAPIV3Root`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kube-aggregator/pkg/controllers/openapiv3/aggregator/aggregator.go#L237-L255
//! [`handleGroupVersion`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kube-aggregator/pkg/controllers/openapiv3/aggregator/aggregator.go#L270-L295
//! [`updateAPIServiceSpecLocked`]: https://github.com/kubernetes/kubernetes/blob/v1.37.0/staging/src/k8s.io/kube-aggregator/pkg/controllers/openapiv3/aggregator/aggregator.go#L165-L196

mod cache;

use std::collections::BTreeMap;

use bytes::Bytes;
use http::header::ACCEPT;
use http::{Request, StatusCode, Uri};
use http_body_util::BodyExt;
use kube::Client;
use kube::client::Body;
use serde::Deserialize;
use twigo_apply::openapi::Document;
use twigo_ipc::{ErrorCode, IpcError};

use crate::errors;

pub use cache::Cache;

const INDEX: &str = "/openapi/v3";

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    Request(#[from] kube::Error),
    #[error("the server serves no OpenAPI document for {0}")]
    NotListed(String),
    #[error("the server lists {0:?} as the address of an OpenAPI document, which has no hash")]
    Address(String),
    #[error("the server answered {0} with something other than the document its hash names")]
    Unverified(String),
    #[error("the OpenAPI document of {0} changed again while Twigo asked for it")]
    Changing(String),
    #[error("{document} is no OpenAPI document Twigo can read: {source}")]
    Decode {
        document: String,
        #[source]
        source: serde_json::Error,
    },
}

impl From<&Error> for IpcError {
    fn from(error: &Error) -> Self {
        match error {
            Error::Request(error) => errors::request(error),
            Error::NotListed(_) => IpcError::new(ErrorCode::OpenapiNotListed, error.to_string()),
            Error::Address(_) | Error::Unverified(_) | Error::Changing(_) => {
                IpcError::new(ErrorCode::OpenapiUnreadable, error.to_string())
            }
            Error::Decode { .. } => IpcError::new(ErrorCode::AnswerUndecodable, error.to_string()),
        }
    }
}

#[derive(Deserialize)]
struct Index {
    paths: BTreeMap<String, Listed>,
}

#[derive(Deserialize)]
struct Listed {
    #[serde(rename = "serverRelativeURL")]
    server_relative_url: String,
}

/// The document of a group/version, from `cache` or else from the server,
/// which stores it there. `group` is empty for the core group.
pub async fn load(
    client: &Client,
    cache: &Cache,
    group: &str,
    version: &str,
) -> Result<Document, Error> {
    let path = if group.is_empty() {
        format!("api/{version}")
    } else {
        format!("apis/{group}/{version}")
    };
    // The document of a group/version that changes between the index and
    // its fetch is redirected to its new hash, which the index lists by
    // then.
    for _ in 0..2 {
        let url = listed(client, &path).await?;
        if let Some(document) = fetch(client, cache, &url).await? {
            let parsed = twigo_panic::blocking(move || Document::parse(&document)).await;
            return parsed.map_err(|source| Error::Decode {
                document: url,
                source,
            });
        }
    }
    Err(Error::Changing(path))
}

/// The address of a group/version's document, from the index.
async fn listed(client: &Client, path: &str) -> Result<String, Error> {
    let (_, body) = get(client, Uri::from_static(INDEX)).await?;
    let index: Index = serde_json::from_slice(&body).map_err(|source| Error::Decode {
        document: INDEX.to_owned(),
        source,
    })?;
    index
        .paths
        .into_iter()
        .find(|(listed, _)| listed == path)
        .map(|(_, listed)| listed.server_relative_url)
        .ok_or_else(|| Error::NotListed(path.to_owned()))
}

/// The bytes of the document at `url`, or `None` when the server redirected
/// the request, since it names a hash that is no longer the document's.
async fn fetch(client: &Client, cache: &Cache, url: &str) -> Result<Option<Bytes>, Error> {
    let address = || Error::Address(url.to_owned());
    let uri: Uri = url.parse().map_err(|_| address())?;
    let hash = uri
        .query()
        .and_then(|query| {
            form_urlencoded::parse(query.as_bytes())
                .find(|(name, _)| name == "hash")
                .map(|(_, hash)| hash.into_owned())
        })
        .filter(|_| uri.path().starts_with("/openapi/v3/"))
        .ok_or_else(address)?;

    let stored = {
        let (cache, url, hash) = (cache.clone(), url.to_owned(), hash.clone());
        twigo_panic::blocking(move || {
            let document = cache.load(&url)?.filter(|document| names(&hash, document));
            Ok::<_, std::io::Error>(document)
        })
        .await
    };
    match stored {
        Ok(Some(document)) => return Ok(Some(document)),
        Ok(None) => {}
        Err(error) => tracing::warn!(url, %error, "could not read a cached OpenAPI document"),
    }

    let (status, document) = get(client, uri).await?;
    if status == StatusCode::MOVED_PERMANENTLY {
        return Ok(None);
    }
    if !names(&hash, &document) {
        return Err(Error::Unverified(url.to_owned()));
    }
    let stored = {
        let (cache, url, document) = (cache.clone(), url.to_owned(), document.clone());
        twigo_panic::blocking(move || cache.store(&url, &document)).await
    };
    if let Err(error) = stored {
        tracing::warn!(url, %error, "could not cache an OpenAPI document");
    }
    Ok(Some(document))
}

/// A successful answer's body, or a redirect, which `Client::send` leaves to
/// its caller.
async fn get(client: &Client, uri: Uri) -> Result<(StatusCode, Bytes), Error> {
    let request = Request::get(uri)
        .header(ACCEPT, "application/json")
        .body(Body::from(Vec::new()))
        .expect("a parsed address and a constant header form a valid request");
    let response = client.send(request).await?;
    let status = response.status();
    let body = response.into_body().collect().await?.to_bytes();
    if status != StatusCode::MOVED_PERMANENTLY && !status.is_success() {
        return Err(Error::Request(errors::refused(status, &body)));
    }
    Ok((status, body))
}

/// Whether `document` is the one that `hash` names.
fn names(hash: &str, document: &[u8]) -> bool {
    let digest = aws_lc_rs::digest::digest(&aws_lc_rs::digest::SHA512, document);
    let hex: String = digest
        .as_ref()
        .iter()
        .map(|byte| format!("{byte:02X}"))
        .collect();
    hex.eq_ignore_ascii_case(hash)
}
