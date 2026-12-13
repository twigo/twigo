//! A write the API server remembers of an object: an entry of its managedFields, which hold one
//! entry for each manager and operation, whose time moves with that manager's latest change of its
//! fields, so a manager's earlier writes are gone. The describers read an object's entries and
//! the cache's decoder a list's, into the one model.

use jiff::Timestamp;
use serde_json::Value;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operation {
    Apply,
    Update,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Write {
    pub manager: String,
    pub operation: Operation,
    pub subresource: Option<String>,
    /// When the manager last changed a field it owns.
    pub time: Option<Timestamp>,
    /// Whether the fields it owns hold `spec.template`.
    pub template: bool,
}

impl Write {
    /// The entry `entry` of an object's managedFields, none where it has no manager or
    /// an operation other than an apply or an update.
    pub fn read(entry: &Value) -> Option<Self> {
        let operation = match entry["operation"].as_str()? {
            "Apply" => Operation::Apply,
            "Update" => Operation::Update,
            _ => return None,
        };
        let text = |value: &Value| {
            value
                .as_str()
                .filter(|text| !text.is_empty())
                .map(str::to_owned)
        };
        Some(Self {
            manager: text(&entry["manager"])?,
            operation,
            subresource: text(&entry["subresource"]),
            time: entry["time"].as_str().and_then(|time| time.parse().ok()),
            template: entry["fieldsV1"]["f:spec"]["f:template"].is_object(),
        })
    }

    /// Whether it wrote through the status subresource, as a controller reports what it saw.
    pub fn is_status(&self) -> bool {
        self.subresource.as_deref() == Some("status")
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
                operation: Operation::Apply,
                subresource: None,
                time: Some("2026-12-01T11:00:00Z".parse().unwrap()),
                template: true,
            }
        );
        let status =
            Write::read(&entry("Update", Some("status"), json!({ "f:status": {} }))).unwrap();
        assert!(!status.template);
        assert!(status.is_status());
        assert!(!write.is_status());
    }

    #[test]
    fn an_entry_of_another_operation_or_with_no_manager_is_none() {
        assert!(Write::read(&entry("Patch", None, json!({}))).is_none());
        let mut nameless = entry("Update", None, json!({}));
        nameless["manager"] = json!("");
        assert!(Write::read(&nameless).is_none());
    }
}
