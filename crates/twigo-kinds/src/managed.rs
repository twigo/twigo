//! A write the API server remembers of an object: an entry of its managedFields, which hold one
//! entry for each manager and operation, whose time moves with that manager's latest change of its
//! fields, so a manager's earlier writes are gone. The describers read an object's entries and
//! the cache's decoder a list's, into the one model.

use jiff::Timestamp;
use serde_json::Value;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub manager: String,
    /// When the manager last changed a field it owns.
    pub time: Option<Timestamp>,
    /// Whether the fields it owns hold `spec.template`.
    pub template: bool,
}

/// Whether an entry of this operation and subresource is a write: an apply or an update, and none
/// through the status subresource, where a controller reports what it saw.
pub fn is_write(operation: &str, subresource: Option<&str>) -> bool {
    matches!(operation, "Apply" | "Update") && subresource != Some("status")
}

impl Write {
    /// The entry `entry` of an object's managedFields, none where it has no manager or
    /// is no [`is_write`].
    pub fn read(entry: &Value) -> Option<Self> {
        if !is_write(entry["operation"].as_str()?, entry["subresource"].as_str()) {
            return None;
        }
        let manager = entry["manager"].as_str().filter(|text| !text.is_empty())?;
        Some(Self {
            manager: manager.to_owned(),
            time: entry["time"].as_str().and_then(|time| time.parse().ok()),
            template: entry["fieldsV1"]["f:spec"]["f:template"].is_object(),
        })
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn entry(operation: &str, subresource: Option<&str>, fields: Value) -> Value {
        let mut entry = json!({
            "manager": "ci-deploy",
            "operation": operation,
            "apiVersion": "apps/v1",
            "time": "2026-12-01T11:00:00Z",
            "fieldsType": "FieldsV1",
            "fieldsV1": fields,
        });
        if let Some(subresource) = subresource {
            entry["subresource"] = json!(subresource);
        }
        entry
    }

    fn image_fields() -> Value {
        json!({ "f:spec": { "f:template": { "f:spec": { "f:containers": {
            "k:{\"name\":\"api\"}": { ".": {}, "f:image": {} }
        } } } } })
    }

    #[test]
    fn an_entry_is_a_write_with_what_it_owns() {
        let write = Write::read(&entry("Apply", None, image_fields())).unwrap();
        assert_eq!(
            write,
            Write {
                manager: "ci-deploy".to_owned(),
                time: Some("2026-12-01T11:00:00Z".parse().unwrap()),
                template: true,
            }
        );
        let scale = Write::read(&entry("Update", Some("scale"), json!({ "f:spec": {} }))).unwrap();
        assert!(!scale.template);
    }

    #[test]
    fn an_entry_through_the_status_subresource_is_none() {
        assert!(Write::read(&entry("Update", Some("status"), json!({ "f:status": {} }))).is_none());
        assert!(Write::read(&entry("Apply", Some("status"), json!({}))).is_none());
    }

    #[test]
    fn an_entry_of_another_operation_or_with_no_manager_is_none() {
        assert!(Write::read(&entry("Patch", None, json!({}))).is_none());
        let mut nameless = entry("Update", None, json!({}));
        nameless["manager"] = json!("");
        assert!(Write::read(&nameless).is_none());
    }
}
