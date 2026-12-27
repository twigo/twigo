//! HTTPS to what is no cluster, an OIDC issuer ([`super::idp`]) and the store of extensions:
//! the CA given or the OS's trust store, the login shell's proxy, a deadline and a bounded body.

use std::io::{self, Read};
use std::time::Duration;

use bytes::Bytes;
use flate2::read::MultiGzDecoder;
use http::header::{ACCEPT_ENCODING, CONTENT_ENCODING, HeaderValue, USER_AGENT};
use http::{Request, Response, StatusCode, Uri};
use http_body_util::{BodyExt, Full, Limited};
use hyper_rustls::{ConfigBuilderExt, HttpsConnector, HttpsConnectorBuilder};
use hyper_util::client::legacy::Client;
use hyper_util::rt::TokioExecutor;
use rustls::RootCertStore;
use rustls::pki_types::CertificateDer;
use rustls::pki_types::pem::PemObject;

use super::dial::{self, Dialer};
use super::proxy::{ProxyEnv, proxy_for};
use crate::errors::innermost;

/// client-go sets none; a refresh that hangs would hold every request.
const TIMEOUT: Duration = Duration::from_secs(30);

/// The store's index, the largest a public address gives, is some hundreds of KiB.
const MAX_PUBLIC: usize = 16 << 20;

/// As the clusters' clients name Twigo, with no actor beside it.
const PRODUCT: &str = concat!("twigo/", env!("CARGO_PKG_VERSION"));

pub(super) struct Https {
    client: Client<HttpsConnector<Dialer>, Full<Bytes>>,
    max_body: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum HttpsError {
    #[error("the certificate authority: {0}")]
    Authority(String),
    #[error("the proxy: {0}")]
    Proxy(String),
    #[error("{uri}: {message}")]
    Request { uri: String, message: String },
    #[error("{0}: no answer in 30 s")]
    Timeout(String),
}

impl Https {
    /// For `server`, whose certificate the PEM of `ca`, or else the OS's trust store, vouches
    /// for, and no body of which is read past `max_body` bytes.
    pub(super) fn new(
        server: &Uri,
        ca: Option<&[u8]>,
        env: &ProxyEnv,
        max_body: usize,
    ) -> Result<Self, HttpsError> {
        let tls = dial::tls().map_err(|error| HttpsError::Authority(error.to_string()))?;
        let tls = match ca {
            Some(pem) => {
                let mut roots = RootCertStore::empty();
                for cert in CertificateDer::pem_slice_iter(pem) {
                    let cert = cert.map_err(|error| HttpsError::Authority(error.to_string()))?;
                    roots
                        .add(cert)
                        .map_err(|error| HttpsError::Authority(error.to_string()))?;
                }
                tls.with_root_certificates(roots)
            }
            None => tls
                .try_with_platform_verifier()
                .map_err(|error| HttpsError::Authority(error.to_string()))?,
        };
        let proxy =
            proxy_for(server, None, env).map_err(|error| HttpsError::Proxy(error.to_string()))?;
        let mut http = dial::http();
        http.enforce_http(false);
        let dialer = Dialer::new(http, proxy.as_ref(), None)
            .map_err(|error| HttpsError::Proxy(error.to_string()))?;
        let connector = HttpsConnectorBuilder::new()
            .with_tls_config(tls.with_no_client_auth())
            .https_or_http()
            .enable_http1()
            .wrap_connector(dialer);
        Ok(Self {
            client: Client::builder(TokioExecutor::new()).build(connector),
            max_body,
        })
    }

    pub(super) async fn send(
        &self,
        uri: &Uri,
        request: Request<Full<Bytes>>,
    ) -> Result<Response<Bytes>, HttpsError> {
        let exchange = async {
            let response = self
                .client
                .request(request)
                .await
                .map_err(|error| failed(uri, innermost(&error)))?;
            let (parts, body) = response.into_parts();
            let body = Limited::new(body, self.max_body)
                .collect()
                .await
                .map_err(|error| failed(uri, error.to_string()))?
                .to_bytes();
            Ok(Response::from_parts(parts, body))
        };
        tokio::time::timeout(TIMEOUT, exchange)
            .await
            .map_err(|_| HttpsError::Timeout(uri.to_string()))?
    }
}

fn failed(uri: &Uri, message: String) -> HttpsError {
    HttpsError::Request {
        uri: uri.to_string(),
        message,
    }
}

/// The body of `uri`, a public address, with its gzip undone, through the login shell's proxy and
/// vouched for by the OS's trust store: an answer of 200 and at most 16 MiB.
pub async fn get(uri: &Uri, env: &ProxyEnv) -> Result<Bytes, HttpsError> {
    let https = Https::new(uri, None, env, MAX_PUBLIC)?;
    let request = Request::get(uri)
        .header(USER_AGENT, HeaderValue::from_static(PRODUCT))
        .header(ACCEPT_ENCODING, HeaderValue::from_static("gzip"))
        .body(Full::default())
        .expect("a GET request builds");
    let (parts, body) = https.send(uri, request).await?.into_parts();
    if parts.status != StatusCode::OK {
        return Err(failed(uri, format!("answered {}", parts.status)));
    }
    let gzipped = parts
        .headers
        .get(CONTENT_ENCODING)
        .is_some_and(|encoding| encoding.as_bytes().eq_ignore_ascii_case(b"gzip"));
    if !gzipped {
        return Ok(body);
    }
    inflated(&body, MAX_PUBLIC).map_err(|error| failed(uri, error.to_string()))
}

fn inflated(gzip: &[u8], most: usize) -> io::Result<Bytes> {
    let mut plain = Vec::new();
    MultiGzDecoder::new(gzip)
        .take(most as u64 + 1)
        .read_to_end(&mut plain)?;
    if plain.len() > most {
        return Err(io::Error::other("the body is too long"));
    }
    Ok(plain.into())
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::GzEncoder;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    use super::*;

    fn gzip(plain: &[u8]) -> Vec<u8> {
        let mut encoder = GzEncoder::new(Vec::new(), Compression::fast());
        encoder.write_all(plain).unwrap();
        encoder.finish().unwrap()
    }

    async fn served(
        status: &str,
        headers: &str,
        body: Vec<u8>,
    ) -> (Uri, tokio::task::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let uri = format!("http://{}/index.json", listener.local_addr().unwrap());
        let head = format!(
            "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n{headers}\r\n",
            body.len()
        );
        let served = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let mut request = Vec::new();
            while !request.ends_with(b"\r\n\r\n") {
                request.push(stream.read_u8().await.unwrap());
            }
            stream.write_all(head.as_bytes()).await.unwrap();
            stream.write_all(&body).await.ok();
            String::from_utf8(request).unwrap()
        });
        (uri.parse().unwrap(), served)
    }

    #[tokio::test]
    async fn a_get_names_twigo_asks_for_gzip_and_undoes_it() {
        let (uri, served) = served("200 OK", "content-encoding: gzip\r\n", gzip(b"index")).await;

        let body = get(&uri, &ProxyEnv::default()).await.unwrap();

        assert_eq!(body, "index");
        let request = served.await.unwrap();
        let product = format!("\r\nuser-agent: twigo/{}\r\n", env!("CARGO_PKG_VERSION"));
        assert!(request.contains(&product), "{request}");
        assert!(
            request.contains("\r\naccept-encoding: gzip\r\n"),
            "{request}"
        );
    }

    #[tokio::test]
    async fn another_status_than_200_is_a_failure_that_names_it() {
        let (uri, _served) = served("404 Not Found", "", b"not here".to_vec()).await;

        let error = get(&uri, &ProxyEnv::default()).await.unwrap_err();

        assert_eq!(error.to_string(), format!("{uri}: answered 404 Not Found"));
    }

    #[tokio::test]
    async fn a_body_past_16_mib_is_refused_as_sent_and_as_inflated() {
        let long = vec![0; MAX_PUBLIC + 1];
        for (headers, body) in [
            ("", long.clone()),
            ("content-encoding: gzip\r\n", gzip(&long)),
        ] {
            let (uri, _served) = served("200 OK", headers, body).await;
            let error = get(&uri, &ProxyEnv::default()).await.unwrap_err();
            assert!(
                matches!(error, HttpsError::Request { .. }),
                "{headers}: {error}"
            );
        }
    }
}
