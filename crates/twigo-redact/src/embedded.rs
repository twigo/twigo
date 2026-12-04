//! The Secrets that a controller's object holds, as an MCP client reads
//! them. A Crossplane provider-kubernetes `Object` keeps the object it makes
//! in `spec.forProvider.manifest` and the one it observes in
//! `status.atProvider.manifest`
//! ([types.go](https://github.com/crossplane-contrib/provider-kubernetes/blob/v1.4.1/apis/cluster/object/v1alpha2/types.go#L77-L97)),
//! a Secret among them, and any other controller may embed one, so each
//! object with `apiVersion: v1` and `kind: Secret` at any depth is masked as
//! a Secret read directly is, the keys of its `stringData` kept with their
//! sizes.

use serde_json::Value;

use super::{SECRET_FIELDS, mask_annotations, mask_secret, masked, secret};

/// Masks each Secret under `value` as [`crate::for_agent`] masks one read
/// directly, but keeps its `stringData`, in which such a manifest is often
/// written: its other fields dropped, each value of `data` and `stringData`
/// and each annotation replaced by its size, and its last-applied
/// annotation dropped; how many values it masked.
pub(crate) fn mask_secrets(value: &mut Value) -> usize {
    if secret(value) {
        if let Some(fields) = value.as_object_mut() {
            fields.retain(|field, _| {
                field == "stringData" || SECRET_FIELDS.contains(&field.as_str())
            });
        }
        let values = masked(value);
        mask_secret(value);
        return values + mask_annotations(value);
    }
    match value {
        Value::Object(map) => map.values_mut().map(mask_secrets).sum(),
        Value::Array(items) => items.iter_mut().map(mask_secrets).sum(),
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use crate::{LAST_APPLIED, mask_for_agent, masks};

    #[test]
    fn a_secret_an_object_holds_keeps_its_keys_and_sizes_at_any_depth() {
        let secret = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": {
                "name": "db",
                "labels": { "app": "db" },
                "annotations": { LAST_APPLIED: "{\"stringData\":{\"password\":\"hunter22\"}}", "note": "hunter22" },
            },
            "type": "Opaque",
            "data": { "password": "aHVudGVyMjI=" },
            "stringData": { "token": "hunter22" },
            "extra": { "copy": "hunter22" },
        });
        let masked = json!({
            "apiVersion": "v1",
            "kind": "Secret",
            "metadata": { "name": "db", "labels": { "app": "db" }, "annotations": { "note": "<8 bytes>" } },
            "type": "Opaque",
            "data": { "password": "<8 bytes>" },
            "stringData": { "token": "<8 bytes>" },
        });
        let object = |secret: &serde_json::Value| {
            json!({
                "apiVersion": "kubernetes.crossplane.io/v1alpha2",
                "kind": "Object",
                "metadata": { "name": "db" },
                "spec": { "forProvider": { "manifest": secret } },
                "status": { "atProvider": { "manifest": secret } },
            })
        };
        let mut shown = object(&secret);
        assert_eq!(mask_for_agent(&mut shown), 6);
        assert_eq!(shown, object(&masked));
        assert_eq!(masks(&shown), 6);

        let gadget = |secret: &serde_json::Value| {
            json!({
                "apiVersion": "example.com/v1",
                "kind": "Gadget",
                "spec": { "parts": [{ "name": "db", "template": { "loose": secret } }] },
            })
        };
        let mut shown = gadget(&secret);
        mask_for_agent(&mut shown);
        assert_eq!(shown, gadget(&masked));
    }

    #[test]
    fn only_a_core_secret_is_masked_and_one_that_is_no_map_whole() {
        let mut gadget = json!({
            "apiVersion": "example.com/v1",
            "kind": "Gadget",
            "spec": {
                "loose": { "apiVersion": "v1", "kind": "Secret", "data": "aHVudGVyMjI=", "stringData": ["hunter22"] },
                "other": { "apiVersion": "example.com/v1", "kind": "Secret", "data": { "password": "hunter22" } },
                "text": "apiVersion: v1\nkind: Secret\n",
            },
        });
        assert_eq!(mask_for_agent(&mut gadget), 2);
        assert_eq!(
            gadget["spec"],
            json!({
                "loose": { "apiVersion": "v1", "kind": "Secret", "data": "<12 bytes>", "stringData": "<12 bytes>" },
                "other": { "apiVersion": "example.com/v1", "kind": "Secret", "data": { "password": "hunter22" } },
                "text": "apiVersion: v1\nkind: Secret\n",
            })
        );
    }
}
