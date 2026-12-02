use percent_encoding::{AsciiSet, NON_ALPHANUMERIC, utf8_percent_encode};
use serde::{Deserialize, Serialize};
use twigo_ipc::{ErrorCode, Gvr, IpcError};

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Resource {
    /// Empty for the core group.
    pub group: String,
    pub version: String,
    /// The plural, such as `pods`.
    pub resource: String,
    pub namespaced: bool,
}

/// What a path segment keeps as it is: the unreserved characters of
/// RFC 3986, which every Kubernetes name is made of.
const SEGMENT: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'.')
    .remove(b'_')
    .remove(b'~');

/// Whether a name can be a path segment, which Kubernetes' own
/// `IsValidPathSegmentName` decides alike: the API server decodes `%2F`
/// before it routes, so escaping would not keep a name in its segment.
pub fn is_segment(name: &str) -> bool {
    !(name.is_empty() || name == "." || name == ".." || name.contains(['/', '%']))
}

pub fn segment(name: &str) -> Result<(), IpcError> {
    if !is_segment(name) {
        return Err(IpcError::new(
            ErrorCode::InternalRequest,
            format!("{name:?} can be no name in a request's path"),
        ));
    }
    Ok(())
}

impl Resource {
    /// The resource of `gvr`, namespaced as discovery says.
    pub fn new(gvr: Gvr, namespaced: bool) -> Self {
        Self {
            group: gvr.group,
            version: gvr.version,
            resource: gvr.resource,
            namespaced,
        }
    }

    pub fn check(&self) -> Result<(), IpcError> {
        if !self.group.is_empty() {
            segment(&self.group)?;
        }
        segment(&self.version)?;
        segment(&self.resource)
    }

    /// Its collection's path, each name escaped.
    pub fn path(&self, scope: &Scope) -> String {
        let segment = |name: &str| utf8_percent_encode(name, SEGMENT).to_string();
        let base = if self.group.is_empty() {
            format!("/api/{}", segment(&self.version))
        } else {
            format!("/apis/{}/{}", segment(&self.group), segment(&self.version))
        };
        let resource = segment(&self.resource);
        match scope {
            Scope::Cluster => format!("{base}/{resource}"),
            Scope::Namespace(namespace) => {
                format!("{base}/namespaces/{}/{resource}", segment(namespace))
            }
        }
    }

    /// The path of one of its objects, each name escaped; refused where a
    /// name can be no path segment, or a namespaced resource has no
    /// namespace.
    pub fn object_path(&self, namespace: Option<&str>, name: &str) -> Result<String, IpcError> {
        self.check()?;
        segment(name)?;
        let scope = match (self.namespaced, namespace) {
            (true, Some(namespace)) => {
                segment(namespace)?;
                Scope::Namespace(namespace.to_owned())
            }
            (true, None) => {
                return Err(IpcError::new(
                    ErrorCode::InternalRequest,
                    format!("{name} names no namespace"),
                ));
            }
            (false, _) => Scope::Cluster,
        };
        let name = utf8_percent_encode(name, SEGMENT);
        Ok(format!("{}/{name}", self.path(&scope)))
    }

    /// As kubectl names it: `pods`, `deployments.apps`.
    pub fn name(&self) -> String {
        if self.group.is_empty() {
            self.resource.clone()
        } else {
            format!("{}.{}", self.resource, self.group)
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum Scope {
    Cluster,
    Namespace(String),
}
