//! HTTPS to an OIDC issuer, for the `auth-provider: oidc` refresh: its CA
//! when the kubeconfig names one, else the OS's trust store, and the login
//! shell's proxy, as client-go's oidc plugin builds its transport
//! (`plugin/pkg/client/auth/oidc/oidc.go`, `newOIDCAuthProvider`).

use bytes::Bytes;
use http::header::{AUTHORIZATION, CONTENT_TYPE};
use http::{Method, Request, StatusCode, Uri};
use http_body_util::Full;

use super::https::{Https, HttpsError};
use super::proxy::ProxyEnv;

/// A discovery document or a token response is a few KiB.
const MAX_BODY: usize = 1 << 20;

pub struct Idp {
    https: Https,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum IdpError {
    #[error("the IdP's certificate authority: {0}")]
    Authority(String),
    #[error("the proxy to the IdP: {0}")]
    Proxy(String),
    #[error("{uri}: {message}")]
    Request { uri: String, message: String },
    #[error("{0}: no answer in 30 s")]
    Timeout(String),
}

impl From<HttpsError> for IdpError {
    fn from(error: HttpsError) -> Self {
        match error {
            HttpsError::Authority(message) => IdpError::Authority(message),
            HttpsError::Proxy(message) => IdpError::Proxy(message),
            HttpsError::Request { uri, message } => IdpError::Request { uri, message },
            HttpsError::Timeout(uri) => IdpError::Timeout(uri),
        }
    }
}

impl Idp {
    /// `ca` is PEM, from `idp-certificate-authority(-data)`.
    pub fn new(issuer: &Uri, ca: Option<&[u8]>, env: &ProxyEnv) -> Result<Self, IdpError> {
        Ok(Self {
            https: Https::new(issuer, ca, env, MAX_BODY)?,
        })
    }

    pub async fn get(&self, uri: &Uri) -> Result<(StatusCode, Bytes), IdpError> {
        let request = Request::builder()
            .method(Method::GET)
            .uri(uri)
            .body(Full::default())
            .expect("a GET request builds");
        self.send(uri, request).await
    }

    /// Posts a form, with `basic` as the `Authorization` header when given.
    pub async fn post_form(
        &self,
        uri: &Uri,
        form: String,
        basic: Option<String>,
    ) -> Result<(StatusCode, Bytes), IdpError> {
        let mut request = Request::builder()
            .method(Method::POST)
            .uri(uri)
            .header(CONTENT_TYPE, "application/x-www-form-urlencoded");
        if let Some(basic) = basic {
            request = request.header(AUTHORIZATION, basic);
        }
        let request = request
            .body(Full::new(Bytes::from(form)))
            .expect("a form request builds");
        self.send(uri, request).await
    }

    async fn send(
        &self,
        uri: &Uri,
        request: Request<Full<Bytes>>,
    ) -> Result<(StatusCode, Bytes), IdpError> {
        let response = self.https.send(uri, request).await?;
        Ok((response.status(), response.into_body()))
    }
}

#[cfg(test)]
mod tests {
    use rcgen::{BasicConstraints, CertificateParams, CertifiedIssuer, IsCa, KeyPair};

    use super::*;

    #[tokio::test]
    async fn a_request_that_gets_no_answer_says_why() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let issuer: Uri = format!(
            "https://127.0.0.1:{}",
            listener.local_addr().unwrap().port()
        )
        .parse()
        .unwrap();
        drop(listener);
        let mut params = CertificateParams::new(Vec::new()).unwrap();
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        let ca = CertifiedIssuer::self_signed(params, KeyPair::generate().unwrap()).unwrap();
        let idp = Idp::new(&issuer, Some(ca.pem().as_bytes()), &ProxyEnv::default()).unwrap();
        let IdpError::Request { message, .. } = idp.get(&issuer).await.unwrap_err() else {
            panic!("the request was made");
        };
        assert!(message.contains("onnection refused"), "{message}");
    }
}
