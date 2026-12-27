//! What the webview may see of an object and of a Helm release
//! (ARCHITECTURE 3.6): managedFields stay in Rust, and so do a Secret's
//! values, a release's values and the Secrets of its manifest until a
//! Reveal, while texts that may quote them are scrubbed of them.
//!
//! Pure, as `twigo-describe` is: no I/O, no tokio and no Kubernetes client.

use std::borrow::Cow;

use base64::Engine;
use base64::alphabet;
use base64::engine::GeneralPurpose;
use base64::engine::general_purpose::PAD;
use serde_json::{Map, Value};
use twigo_ipc::{ErrorCode, IpcError};

mod credentials;
mod embedded;
mod gitops;
mod held;
pub mod manifest;
mod scrub;
pub mod values;

pub use credentials::mask_credentials;
pub use held::{Held, Size};
pub use scrub::{HIDDEN, revealed_text, scrub, scrubbed, scrubbed_text, secret_values};

/// Holds the whole object as last applied, a Secret's values in clear.
const LAST_APPLIED: &str = "kubectl.kubernetes.io/last-applied-configuration";

/// The other annotations that hold a copy of the object as a tool applied
/// it: wrangler's, which k3s and RKE2 write on what they apply from their
/// manifests directory
/// ([controller.go](https://github.com/k3s-io/k3s/blob/v1.34.1%2Bk3s1/pkg/deploy/controller.go#L254)),
/// its JSON with each string cut to 64 bytes, gzipped, in base64
/// ([desiredset_compare.go](https://github.com/rancher/wrangler/blob/v3.2.3/pkg/apply/desiredset_compare.go#L350-L399));
/// and kapp's, the object as compact JSON
/// ([resource_with_history.go](https://github.com/carvel-dev/kapp/blob/v0.64.2/pkg/kapp/diff/resource_with_history.go#L75-L92)),
/// and the diffs of its last change, which kapp v0.20.0 still wrote
/// ([resource_with_history.go](https://github.com/carvel-dev/kapp/blob/v0.20.0/pkg/kapp/diff/resource_with_history.go#L74-L83)).
const COPIES: [&str; 4] = [
    "objectset.rio.cattle.io/applied",
    "kapp.k14s.io/original",
    "kapp.k14s.io/original-diff",
    "kapp.k14s.io/original-diff-full",
];

/// The object as a view shows it: managedFields dropped, for a Secret each
/// value replaced by its size and the last-applied annotation dropped, and
/// for a ConfigMap that holds a Helm release its `release` replaced by its
/// size and the last-applied annotation dropped.
pub fn for_view(object: Value) -> Value {
    let release = holds_helm_release(&object);
    for_view_as(object, release)
}

/// What an MCP client reads of a Secret: nothing that holds a value.
const SECRET_FIELDS: [&str; 6] = [
    "apiVersion",
    "kind",
    "metadata",
    "type",
    "immutable",
    "data",
];

/// The fields of a ConfigMap and a Secret whose values a describer measures.
const MEASURED: [&str; 2] = ["data", "binaryData"];

/// The object as an MCP client reads it (ARCHITECTURE 6.6): as
/// [`for_view`] shows it, a Secret only with its metadata, its type,
/// whether it is immutable and each key of `data` with its value's size, so
/// never its `stringData`, masked as [`mask_for_agent`] does, and with the
/// credentials masked in what a ConfigMap holds too.
pub fn for_agent(object: Value) -> Value {
    let mut object = for_view(object);
    if secret(&object)
        && let Some(fields) = object.as_object_mut()
    {
        fields.retain(|field, _| SECRET_FIELDS.contains(&field.as_str()));
    }
    mask_by_kind(&mut object);
    mask_credentials(&mut object);
    object
}

/// Masks `object` for a describer whose answer an MCP client reads: what
/// [`mask_by_kind`] masks, and the credentials in its texts
/// ([`mask_credentials`]) while a header's name and its value are still
/// beside each other. What a ConfigMap or a Secret holds is left as it is,
/// since the describer says each value's size and never the value.
pub fn mask_for_agent(object: &mut Value) {
    mask_by_kind(object);
    let measured = secret(object) || config_map(object);
    for (field, value) in object.as_object_mut().into_iter().flatten() {
        if !(measured && MEASURED.contains(&field.as_str())) {
            mask_credentials(value);
        }
    }
}

/// Masks what a view shows of `object` and an MCP client never reads: each
/// annotation of a Secret replaced by its size, as `data`'s are, and its
/// last-applied one dropped, since an annotation may hold a value in clear
/// (OpenShift's `openshift.io/token-secret.value` holds a token); of any
/// other object each annotation of [`COPIES`] replaced by its size; of a
/// ConfigMap Helm 2 kept a release in, its `release` masked as [`for_view`]
/// masks Helm 3's; and of an object whose group is not Kubernetes's own, its
/// last-applied annotation, which holds it again, dropped, the Helm values it
/// holds ([`gitops::mask_values`]) and each Secret it holds
/// ([`embedded::mask_secrets`]).
fn mask_by_kind(object: &mut Value) {
    if secret(object) {
        drop_last_applied(object);
        mask_annotations(object);
        return;
    }
    mask_copies(object);
    if holds_tiller_release(object) {
        mask_release(object);
    }
    if foreign(object) {
        drop_last_applied(object);
        gitops::mask_values(object);
        embedded::mask_secrets(object);
    }
}

/// Each annotation of `object` that [`COPIES`] names replaced by its size.
fn mask_copies(object: &mut Value) {
    if let Some(annotations) = annotations(object) {
        for copy in COPIES {
            if let Some(value) = annotations.get_mut(copy) {
                *value = Value::String(mask(text(value).len() as u64));
            }
        }
    }
}

/// Each annotation of `object` replaced by its size.
fn mask_annotations(object: &mut Value) {
    if let Some(annotations) = annotations(object) {
        for value in annotations.values_mut() {
            *value = Value::String(mask(text(value).len() as u64));
        }
    }
}

fn annotations(object: &mut Value) -> Option<&mut Map<String, Value>> {
    object
        .get_mut("metadata")
        .and_then(|metadata| metadata.get_mut("annotations"))
        .and_then(Value::as_object_mut)
}

/// Whether `object`'s group is not Kubernetes's own but a controller's,
/// whose fields Twigo cannot know.
fn foreign(object: &Value) -> bool {
    !group(object).is_some_and(kubernetes)
}

/// The group of `object`'s `apiVersion`, the core group's empty.
fn group(object: &Value) -> Option<&str> {
    object["apiVersion"]
        .as_str()
        .map(|version| version.split_once('/').map_or("", |(group, _)| group))
}

/// Whether `group` is Kubernetes's own: the core group, one with no dot,
/// which no CustomResourceDefinition may take
/// ([validation.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apis/apiextensions/validation/validation.go#L358-L364)),
/// or `k8s.io`, `kubernetes.io` or a domain under them, which Kubernetes
/// keeps for the APIs it reviews
/// ([helpers.go](https://github.com/kubernetes/kubernetes/blob/v1.37.2/staging/src/k8s.io/apiextensions-apiserver/pkg/apihelpers/helpers.go#L31-L41)).
fn kubernetes(group: &str) -> bool {
    !group.contains('.')
        || ["k8s.io", "kubernetes.io"].iter().any(|domain| {
            group
                .strip_suffix(domain)
                .is_some_and(|rest| rest.is_empty() || rest.ends_with('.'))
        })
}

fn secret(object: &Value) -> bool {
    object["apiVersion"] == "v1" && object["kind"] == "Secret"
}

/// [`for_view`] of one version of an object, masking the `release` of a
/// ConfigMap where `release` says that a version of it holds a Helm
/// release, as each side of an edit's diff does, so that an edit that
/// drops or changes `owner: helm` shows no release.
pub fn for_view_as(mut object: Value, release: bool) -> Value {
    if let Some(metadata) = object.get_mut("metadata").and_then(Value::as_object_mut) {
        metadata.remove("managedFields");
    }
    if secret(&object) {
        mask_secret(&mut object);
    } else if release && config_map(&object) {
        mask_release(&mut object);
    }
    object
}

/// The `release` of a ConfigMap that holds one replaced by its size, and
/// the last-applied annotation, which holds it again, dropped.
fn mask_release(config_map: &mut Value) {
    if let Some(release) = config_map
        .get_mut("data")
        .and_then(|data| data.get_mut("release"))
    {
        *release = Value::String(mask(release.as_str().map_or(0, str::len) as u64));
    }
    drop_last_applied(config_map);
}

/// Whether `object` is a ConfigMap that Helm's ConfigMap driver keeps a
/// release in, whose `release` holds the release's values and manifest as
/// a Secret's would.
pub fn holds_helm_release(object: &Value) -> bool {
    config_map(object) && object["metadata"]["labels"]["owner"] == "helm"
}

/// The size of the release that [`mask_for_agent`] masked in a ConfigMap of
/// Helm 2's, as its mask says it; none for any other object.
pub fn masked_release(object: &Value) -> Option<u64> {
    if !holds_tiller_release(object) {
        return None;
    }
    object["data"]["release"].as_str().and_then(masked_size)
}

/// Whether `object` is a ConfigMap that Helm 2's Tiller keeps a release in,
/// labelled `OWNER: TILLER`, whose `release` holds the release, its values and
/// manifest among it, gzipped and in base64
/// ([cfgmaps.go](https://github.com/helm/helm/blob/v2.17.0/pkg/storage/driver/cfgmaps.go#L232-L259),
/// [util.go](https://github.com/helm/helm/blob/v2.17.0/pkg/storage/driver/util.go#L35-L51)).
pub fn holds_tiller_release(object: &Value) -> bool {
    config_map(object) && object["metadata"]["labels"]["OWNER"] == "TILLER"
}

fn config_map(object: &Value) -> bool {
    object["apiVersion"] == "v1" && object["kind"] == "ConfigMap"
}

/// A Secret with each value replaced by its size and the last-applied
/// annotation dropped.
fn mask_secret(secret: &mut Value) {
    mask_secret_with(secret, |_| None, |_, _| None);
}

/// [`mask_secret`], each value that `changed` picks, and each `data` or
/// `stringData` masked whole that `changed_whole` picks, reading as the
/// side they return says.
fn mask_secret_with(
    secret: &mut Value,
    changed: impl Fn(&Entry<'_>) -> Option<Side>,
    changed_whole: impl Fn(Field, &Value) -> Option<Side>,
) {
    let masks: Vec<(Field, String, String)> = entries(secret)
        .map(|entry| {
            let mask = marked(entry.bytes(), changed(&entry));
            (entry.field, entry.key.to_owned(), mask)
        })
        .collect();
    for (field, key, mask) in masks {
        secret[field.name()][key] = Value::String(mask);
    }
    let whole: Vec<(Field, String)> = loose(secret)
        .map(|(field, value)| {
            let bytes = text(value).len() as u64;
            (field, marked(bytes, changed_whole(field, value)))
        })
        .collect();
    for (field, mask) in whole {
        secret[field.name()] = Value::String(mask);
    }
    drop_last_applied(secret);
}

fn drop_last_applied(object: &mut Value) {
    if let Some(annotations) = annotations(object) {
        annotations.remove(LAST_APPLIED);
    }
}

fn mask(bytes: u64) -> String {
    format!("<{bytes} bytes>")
}

/// Which of a comparison's two revisions a text is of: a value that
/// differs from its counterpart reads `<N bytes, before>` in the lower
/// revision's and `<N bytes, after>` in the higher's, so that a diff of
/// the two marks its line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Side {
    Before,
    After,
}

fn marked(bytes: u64, changed: Option<Side>) -> String {
    match changed {
        Some(Side::Before) => format!("<{bytes} bytes, before>"),
        Some(Side::After) => format!("<{bytes} bytes, after>"),
        None => mask(bytes),
    }
}

/// Where a Secret keeps a value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    /// In base64.
    Data,
    /// As text, which the server writes over `data`.
    StringData,
}

impl Field {
    pub fn name(self) -> &'static str {
        match self {
            Field::Data => "data",
            Field::StringData => "stringData",
        }
    }
}

/// One value of a Secret, which has no `Debug`, as it would print the value.
#[derive(Clone, Copy)]
pub struct Entry<'a> {
    pub field: Field,
    pub key: &'a str,
    pub value: &'a Value,
}

impl<'a> Entry<'a> {
    /// Its size in bytes. A value of `data` counts the bytes its base64
    /// stands for, from its length, never decoded; one that is no base64,
    /// which the API server never serves and only a release's manifest can
    /// hold, counts its text, as its Reveal shows it.
    pub fn bytes(&self) -> u64 {
        let text = self.text();
        match self.field {
            Field::Data => decoded_len(&text).unwrap_or(text.len()) as u64,
            Field::StringData => text.len() as u64,
        }
    }

    /// The value's text: a string's, none for null, and the JSON of any
    /// other value.
    pub fn text(&self) -> Cow<'a, str> {
        text(self.value)
    }
}

/// A value's text: a string's, none for null, and the JSON of any other
/// value, which only a release's manifest can hold.
fn text(value: &Value) -> Cow<'_, str> {
    match value {
        Value::String(text) => Cow::Borrowed(text),
        Value::Null => Cow::Borrowed(""),
        other => Cow::Owned(other.to_string()),
    }
}

/// Go's `base64.StdEncoding`: padding wanted, the bits after the last byte
/// unchecked.
const GO_BASE64: GeneralPurpose = GeneralPurpose::new(
    &alphabet::STANDARD,
    PAD.with_decode_allow_trailing_bits(true),
);

/// The bytes `text` stands for as Go's `base64.StdEncoding` decodes it,
/// which the API server reads a Secret's `data` with and Helm the release
/// it stores; None for text it refuses. Go's decoder skips `\r` and `\n`
/// wherever they stand, as in a value written over several lines
/// ([base64.go](https://github.com/golang/go/blob/go1.27.1/src/encoding/base64/base64.go#L307-L401)).
pub fn decode_base64(text: &[u8]) -> Option<Vec<u8>> {
    let line_break = |byte: &u8| matches!(byte, b'\r' | b'\n');
    let text = if text.iter().any(line_break) {
        Cow::Owned(
            text.iter()
                .copied()
                .filter(|byte| !line_break(byte))
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    };
    GO_BASE64.decode(&*text).ok()
}

/// How many bytes [`decode_base64`] gives of `text`, from its symbols and
/// padding, with nothing allocated; None where it gives none.
fn decoded_len(text: &str) -> Option<usize> {
    let (mut symbols, mut padding) = (0, 0);
    for byte in text.bytes() {
        match byte {
            b'\r' | b'\n' => {}
            b'=' => padding += 1,
            _ if padding > 0 => return None,
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'+' | b'/' => symbols += 1,
            _ => return None,
        }
    }
    ((symbols + padding) % 4 == 0 && padding <= 2).then_some(symbols * 3 / 4)
}

/// A Secret's values: those of `data`, then those of `stringData`, each in
/// the order of its keys.
pub fn entries(secret: &Value) -> impl Iterator<Item = Entry<'_>> {
    [Field::Data, Field::StringData]
        .into_iter()
        .flat_map(move |field| {
            secret[field.name()]
                .as_object()
                .into_iter()
                .flatten()
                .map(move |(key, value)| Entry { field, key, value })
        })
}

/// A `data` or `stringData` that is neither a map nor null, which only a
/// release's manifest can hold, and which a mask hides whole.
fn loose(secret: &Value) -> impl Iterator<Item = (Field, &Value)> {
    [Field::Data, Field::StringData]
        .into_iter()
        .filter_map(move |field| {
            secret
                .get(field.name())
                .filter(|value| !value.is_object() && !value.is_null())
                .map(|value| (field, value))
        })
}

/// What a Secret holds: each value of `data` and `stringData`, and either
/// one whole where it is not a map.
fn contents(secret: &Value) -> impl Iterator<Item = (Field, &Value)> {
    entries(secret)
        .map(|entry| (entry.field, entry.value))
        .chain(loose(secret))
}

/// Whether `text` reads as what [`for_view`] puts in place of a Secret's
/// value, as a mask left where a value should be.
pub fn is_mask(text: &str) -> bool {
    masked_size(text).is_some()
}

/// The length of the mask that `text` begins with, if it does.
fn first_mask(text: &str) -> Option<usize> {
    let size = text.strip_prefix('<')?;
    let digits = size.bytes().take_while(u8::is_ascii_digit).count();
    (digits > 0 && size[digits..].starts_with(" bytes>")).then_some(1 + digits + " bytes>".len())
}

/// The size a mask says of what it replaced.
fn masked_size(text: &str) -> Option<u64> {
    text.strip_prefix('<')
        .and_then(|rest| rest.strip_suffix(" bytes>"))
        .filter(|size| !size.is_empty() && size.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|size| size.parse().ok())
}

/// How many masks `value` holds at any depth, as an answer to an MCP client
/// counts them once it is cut: a text that reads as one, and each that stands
/// in a text in place of a credential.
pub fn masks(value: &Value) -> usize {
    match value {
        Value::String(text) => text
            .match_indices('<')
            .filter(|(at, _)| first_mask(&text[*at..]).is_some())
            .count(),
        Value::Array(items) => items.iter().map(masks).sum(),
        Value::Object(map) => map.values().map(masks).sum(),
        Value::Bool(_) | Value::Null | Value::Number(_) => 0,
    }
}

/// A Secret's value of `key` (ARCHITECTURE 3.6): its text, or its base64 when
/// it is not UTF-8, and whether it is; refused for any other kind.
pub fn secret_value(object: &Value, key: &str) -> Result<(String, bool), IpcError> {
    if !secret(object) {
        return Err(IpcError::new(
            ErrorCode::SecretNotASecret,
            "only a Secret's values are revealed".to_owned(),
        ));
    }
    value_of(object, key)
}

/// A Secret's value of `key` as [`secret_value`] gives it: `stringData`'s,
/// which the server writes over `data`, else `data`'s decoded, or as written
/// when it is no base64, which only a release's manifest can hold.
fn value_of(secret: &Value, key: &str) -> Result<(String, bool), IpcError> {
    let entry = entries(secret)
        .filter(|entry| entry.key == key)
        .last()
        .ok_or_else(|| {
            IpcError::new(
                ErrorCode::SecretNoKey,
                format!("the Secret has no key {key}"),
            )
        })?;
    let text = entry.text();
    if entry.field == Field::StringData {
        return Ok((text.into_owned(), false));
    }
    Ok(
        match decode_base64(text.as_bytes()).map(String::from_utf8) {
            Some(Ok(decoded)) => (decoded, false),
            Some(Err(_)) => (text.into_owned(), true),
            None => (text.into_owned(), false),
        },
    )
}

/// `text` with each of `names` that stands in it as a whole token replaced by
/// what `with` makes of the name's index, so that a short name does not garble
/// the words around it.
///
/// The longest of the names that start at one place wins, and a replacement is
/// never read again, so a name that an earlier replacement spells is not
/// replaced inside it.
pub fn whole_tokens_replaced<N: AsRef<str>>(
    text: &str,
    names: &[N],
    mut with: impl FnMut(usize) -> String,
) -> String {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    let mut found = Vec::new();
    for (index, name) in names.iter().enumerate() {
        let name = name.as_ref();
        let (Some(first), Some(last)) = (name.chars().next(), name.chars().next_back()) else {
            continue;
        };
        for (start, _) in text.match_indices(name) {
            let end = start + name.len();
            let joins_word = (word(first) && text[..start].chars().next_back().is_some_and(word))
                || (word(last) && text[end..].chars().next().is_some_and(word));
            if !joins_word {
                found.push((start, end, index));
            }
        }
    }
    found.sort_by_key(|&(start, end, _)| (start, std::cmp::Reverse(end)));
    let mut replaced = String::with_capacity(text.len());
    let mut from = 0;
    for (start, end, index) in found {
        if start < from {
            continue;
        }
        replaced.push_str(&text[from..start]);
        replaced.push_str(&with(index));
        from = end;
    }
    replaced.push_str(&text[from..]);
    replaced
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn a_describer_s_object_is_scanned_but_for_the_values_it_measures() {
        let url = "postgres://app:hunter22@db";
        let object = |kind: &str| {
            json!({
                "apiVersion": "v1",
                "kind": kind,
                "metadata": { "name": "o", "labels": { "url": url } },
                "data": { "url": url },
            })
        };
        for (kind, data) in [
            ("ConfigMap", url),
            ("Secret", url),
            ("Gadget", "postgres://<12 bytes>@db"),
        ] {
            let mut shown = object(kind);
            mask_for_agent(&mut shown);
            let label = &shown["metadata"]["labels"]["url"];
            assert_eq!(label, "postgres://<12 bytes>@db", "{kind}");
            assert_eq!(shown["data"]["url"], data, "{kind}");
        }
        let shown = for_agent(object("ConfigMap"));
        assert_eq!(shown["data"]["url"], "postgres://<12 bytes>@db");
    }

    #[test]
    fn a_name_is_replaced_only_as_a_whole_token_and_the_longest_wins() {
        let names = ["prod", "prod-eu", "eu"];
        let replaced =
            whole_tokens_replaced("prod-eu, prod, prods, a-eu eu_1 eu.", &names, |index| {
                format!("<{index}>")
            });
        assert_eq!(replaced, "<1>, <0>, prods, a-<2> eu_1 <2>.");
    }

    #[test]
    fn a_replacement_is_not_read_again() {
        let names = ["prod", "context"];
        let replaced = whole_tokens_replaced("prod", &names, |_| "<context-1>".to_owned());
        assert_eq!(replaced, "<context-1>");
    }

    #[test]
    fn a_secret_keeps_its_keys_and_sizes_only() {
        let shown = for_view(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "db",
                "annotations": {
                    LAST_APPLIED: "{\"data\":{\"password\":\"aHVudGVyMg==\"}}",
                    "team": "payments",
                },
                "managedFields": [{ "manager": "kubectl" }],
            },
            "data": { "password": "aHVudGVyMg==" },
            "stringData": { "token": "hunter2" },
        }));
        let text = shown.to_string();
        assert!(
            !text.contains("hunter2") && !text.contains("aHVudGVyMg"),
            "{text}"
        );
        assert_eq!(shown["data"]["password"], "<7 bytes>");
        assert_eq!(shown["stringData"]["token"], "<7 bytes>");
        assert_eq!(
            shown["metadata"]["annotations"],
            json!({ "team": "payments" })
        );
        assert!(shown["metadata"].get("managedFields").is_none());
    }

    #[test]
    fn an_agent_reads_a_secret_s_metadata_type_and_sizes_and_nothing_else() {
        let shown = for_agent(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "db",
                "annotations": {
                    LAST_APPLIED: "{\"data\":{\"password\":\"aHVudGVyMg==\"}}",
                    "openshift.io/token-secret.value": "hunter2",
                    "team": "payments",
                },
                "managedFields": [{ "manager": "kubectl" }],
            },
            "type": "Opaque",
            "immutable": true,
            "data": { "password": "aHVudGVyMg==" },
            "stringData": { "token": "hunter2" },
            "extra": { "copy": "hunter2" },
        }));
        assert_eq!(
            shown,
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": {
                    "name": "db",
                    "annotations": { "openshift.io/token-secret.value": "<7 bytes>", "team": "<8 bytes>" },
                },
                "type": "Opaque",
                "immutable": true,
                "data": { "password": "<7 bytes>" },
            })
        );
        assert_eq!(masks(&shown), 3);
        let config = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": { "name": "settings" },
            "data": { "mode": "fast", "note": "<7 byte>" },
        });
        assert_eq!(for_agent(config.clone()), config);
        assert_eq!(masks(&config), 0);
    }

    #[test]
    fn an_annotation_that_copies_the_object_is_its_size_in_every_kind() {
        let annotations = json!({
            "objectset.rio.cattle.io/applied": "H4sIAAAAAAAA/6pWKkktLlGyUlAqzs9NVdJRKs7PTQUA",
            "kapp.k14s.io/original": "{\"data\":{\"password\":\"hunter22\"}}",
            "kapp.k14s.io/original-diff": "  2 + password: hunter22",
            "kapp.k14s.io/original-diff-full": "",
            "kapp.k14s.io/original-diff-md5": "58e0494c51d30eb3494f7c9198986bb9",
            "team": "data",
        });
        let masked = json!({
            "objectset.rio.cattle.io/applied": "<44 bytes>",
            "kapp.k14s.io/original": "<32 bytes>",
            "kapp.k14s.io/original-diff": "<24 bytes>",
            "kapp.k14s.io/original-diff-full": "<0 bytes>",
            "kapp.k14s.io/original-diff-md5": "58e0494c51d30eb3494f7c9198986bb9",
            "team": "data",
        });
        for (api_version, kind) in [
            ("v1", "ConfigMap"),
            ("apps/v1", "Deployment"),
            ("helm.cattle.io/v1", "HelmChart"),
        ] {
            let object = json!({
                "apiVersion": api_version,
                "kind": kind,
                "metadata": { "name": "db", "annotations": annotations },
            });
            let shown = for_agent(object.clone());
            assert_eq!(shown["metadata"]["annotations"], masked, "{kind}");
            assert_eq!(masks(&shown), 4, "{kind}");
            assert_eq!(for_view(object.clone()), object, "{kind}");
        }
    }

    #[test]
    fn a_config_map_helm_2_kept_a_release_in_shows_an_agent_its_size() {
        let tiller = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "web.v1",
                "namespace": "kube-system",
                "labels": { "NAME": "web", "OWNER": "TILLER", "STATUS": "DEPLOYED", "VERSION": "1" },
                "annotations": { LAST_APPLIED: "{\"data\":{\"release\":\"H4sI\"}}" },
            },
            "data": { "release": "H4sIAAAAAAAC/w==" },
        });
        let shown = for_agent(tiller.clone());
        assert_eq!(shown["data"], json!({ "release": "<16 bytes>" }));
        assert_eq!(shown["metadata"]["annotations"], json!({}));
        assert_eq!(masks(&shown), 1);
        assert_eq!(for_view(tiller.clone()), tiller);
    }

    #[test]
    fn values_of_kubernetes_s_own_groups_stay_as_they_are() {
        for (api_version, kind) in [
            ("v1", "ConfigMap"),
            ("apps/v1", "Deployment"),
            ("apiextensions.k8s.io/v1", "CustomResourceDefinition"),
            ("gateway.networking.k8s.io/v1", "HTTPRoute"),
            ("example.kubernetes.io/v1", "Widget"),
        ] {
            let object = json!({
                "apiVersion": api_version,
                "kind": kind,
                "metadata": { "annotations": { LAST_APPLIED: "{}" } },
                "spec": {
                    "values": { "mode": "fast" },
                    "valuesContent": "mode: fast",
                    "manifest": { "apiVersion": "v1", "kind": "Secret", "stringData": { "password": "hunter22" } },
                },
            });
            let mut shown = object.clone();
            mask_for_agent(&mut shown);
            assert_eq!(shown, object, "{api_version}");
        }
        for group in ["x-k8s.io", "notk8s.io", "k8s.io.example.com"] {
            assert!(!kubernetes(group), "{group}");
        }
    }

    #[test]
    fn a_value_counts_what_its_base64_stands_for_without_decoding_it() {
        let shown = for_view(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "data": { "one": "aA==", "two": "aGk=", "three": "aGkh", "empty": "", "bad": "not base64!", "lines": "aHVu\ndGVyMg==\n" },
        }));
        assert_eq!(
            shown["data"],
            json!({
                "one": "<1 bytes>",
                "two": "<2 bytes>",
                "three": "<3 bytes>",
                "empty": "<0 bytes>",
                "bad": "<11 bytes>",
                "lines": "<7 bytes>",
            })
        );
    }

    #[test]
    fn a_value_of_data_reads_as_the_api_server_decodes_it() {
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "data": { "lines": "aHVu\r\ndGVyMg==\n", "loose": "aGl=", "short": "aGk" },
        });
        assert_eq!(
            secret_value(&secret, "lines").unwrap(),
            ("hunter2".to_owned(), false)
        );
        assert_eq!(
            secret_value(&secret, "loose").unwrap(),
            ("hi".to_owned(), false),
            "Go leaves the bits after the last byte unchecked"
        );
        assert_eq!(
            secret_value(&secret, "short").unwrap(),
            ("aGk".to_owned(), false),
            "Go wants the padding"
        );
        assert_eq!(for_view(secret)["data"]["short"], "<3 bytes>");
    }

    #[test]
    fn a_mask_is_only_what_a_view_writes_for_a_value() {
        for mask in ["<7 bytes>", "<0 bytes>", "<12345 bytes>"] {
            assert!(is_mask(mask), "{mask}");
        }
        for not in [
            "<bytes>",
            "< bytes>",
            "<7 byte>",
            "7 bytes>",
            "<x bytes>",
            "hunter2",
        ] {
            assert!(!is_mask(not), "{not}");
        }
    }

    #[test]
    fn each_mask_counts_alone_or_inside_a_text() {
        assert_eq!(
            masks(&json!({
                "alone": ["<7 bytes>", "<b>", "7 < 8"],
                "inside": "postgres://<14 bytes>@db and <3 bytes>, not <x bytes> or <<",
            })),
            3
        );
    }

    #[test]
    fn a_secret_gains_no_field_it_lacks() {
        let shown = for_view(json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": { "name": "empty" },
            "type": "Opaque",
        }));
        assert_eq!(
            shown,
            json!({
                "apiVersion": "v1",
                "kind": "Secret",
                "metadata": { "name": "empty" },
                "type": "Opaque",
            })
        );
    }

    #[test]
    fn other_kinds_keep_their_data_and_annotations() {
        let config = json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "metadata": {
                "name": "settings",
                "annotations": { LAST_APPLIED: "{}" },
                "managedFields": [{ "manager": "kubectl" }],
            },
            "data": { "mode": "fast" },
        });
        let shown = for_view(config.clone());
        assert_eq!(shown["data"], config["data"]);
        assert_eq!(
            shown["metadata"]["annotations"],
            config["metadata"]["annotations"]
        );
        assert!(shown["metadata"].get("managedFields").is_none());
    }

    #[test]
    fn a_secret_reveals_its_text_or_the_base64_of_its_bytes() {
        let secret = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "data": { "password": "aHVudGVyMg==", "key.der": "MIIBCgKCAQEA/w==" },
        });
        let value = secret_value(&secret, "password").unwrap();
        assert_eq!(value, ("hunter2".to_owned(), false));
        let value = secret_value(&secret, "key.der").unwrap();
        assert_eq!(value, ("MIIBCgKCAQEA/w==".to_owned(), true));
        let missing = secret_value(&secret, "token").unwrap_err();
        assert_eq!(missing.code, ErrorCode::SecretNoKey);
        let written = serde_json::json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "data": { "both": "aHVudGVyMg==", "bad": "not base64!" },
            "stringData": { "both": "typed", "token": "s3cret" },
        });
        let value = secret_value(&written, "token").unwrap();
        assert_eq!(value, ("s3cret".to_owned(), false));
        let value = secret_value(&written, "both").unwrap();
        assert_eq!(value, ("typed".to_owned(), false), "stringData wins");
        let value = secret_value(&written, "bad").unwrap();
        assert_eq!(value, ("not base64!".to_owned(), false));
        let config = serde_json::json!({
            "apiVersion": "v1",
            "kind": "ConfigMap",
            "data": { "password": "aHVudGVyMg==" },
        });
        let refused = secret_value(&config, "password").unwrap_err();
        assert_eq!(refused.code, ErrorCode::SecretNotASecret);
    }
}
