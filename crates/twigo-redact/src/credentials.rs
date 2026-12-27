//! Credentials in any text an MCP client reads (ARCHITECTURE 6.6), found by
//! their format alone: a net under the masking by what an object is, for
//! the formats whose false positives are rare. Each match is masked as a
//! Secret's value is, by its size.

use std::collections::BTreeSet;
use std::sync::LazyLock;

use regex::Regex;
use serde_json::{Map, Value};

use super::scrub::SHORTEST_TOKEN;
use super::{first_mask, is_mask, mask, whole_tokens_replaced};

/// The headers whose value is a credential, as Headlamp's AI assistant masks
/// them: ai-assistant-0.5.0-alpha, `redactSecrets.ts` L86-L100.
macro_rules! headers {
    () => {
        "authorization|x-api-key|x-auth-token"
    };
}

/// The formats, each with one group, the part it masks.
const FORMATS: [&str; 19] = [
    // A PEM block, to its footer or, cut short, to the text's end: Headlamp's
    // `redactPemBlocks`, ai-assistant-0.5.0-alpha, `redactSecrets.ts` L220-L246.
    r"(-----BEGIN [A-Z0-9 ]{1,64}-----(?s:.*?)(?:-----END [A-Z0-9 ]{1,64}-----|\z))",
    // A PEM block in base64 to the end of its line, as a kubeconfig's
    // certificate and key data and a webhook's `caBundle` hold it:
    // `LS0tLS1CRUdJTi` is `-----BEGIN ` in base64.
    r"(?-u:\b)(LS0tLS1CRUdJTi[A-Za-z0-9+/]*={0,2})",
    // A JWT, such as a ServiceAccount's token: Headlamp's `redactJwts`, L164-L191.
    r"(?-u:\b)(eyJ[A-Za-z0-9_-]{8,}\.eyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]*)",
    // gitleaks v8.30.1 `config/gitleaks.toml`, `aws-access-token`.
    r"(?-u:\b)((?:A3T[A-Z0-9]|AKIA|ASIA|ABIA|ACCA)[A-Z2-7]{16})(?-u:\b)",
    // gitleaks `github-pat`, `github-oauth`, `github-app-token`,
    // `github-refresh-token` and `github-fine-grained-pat`.
    r"(?-u:\b)((?:ghp|gho|ghu|ghs|ghr)_[0-9A-Za-z]{36,}|github_pat_[0-9A-Za-z_]{82,})",
    // gitleaks' `gitlab-*` tokens but the session cookie.
    r"(?-u:\b)((?:glpat|gldt|glrt|glptt|glcbt|glffct|glft|glimt|glagent|gloas|glsoat)-[0-9A-Za-z_.-]{20,}|GR1348941[0-9A-Za-z_-]{20,})",
    // gitleaks' `slack-*` tokens, then its `slack-webhook-url`'s secret path.
    r"(?-u:\b)(xox[abeoprs]-[0-9A-Za-z-]{10,}|xapp-[0-9]-[0-9A-Za-z-]{10,})",
    r"hooks\.slack\.com/((?:services|workflows|triggers)/[A-Za-z0-9+/]{20,})",
    // gitleaks `gcp-api-key`; Headlamp's Google OAuth client secrets, L74-L75.
    r"(?-u:\b)(AIza[0-9A-Za-z_-]{35}|GOCSPX-[0-9A-Za-z_-]{10,})",
    // gitleaks `openai-api-key`: each key holds `T3BlbkFJ`, `OpenAI` in base64.
    r"(?-u:\b)(sk-(?:(?:proj|svcacct|admin)-)?[0-9A-Za-z_-]{20,}T3BlbkFJ[0-9A-Za-z_-]{20,})",
    // gitleaks `anthropic-api-key` and `anthropic-admin-api-key`.
    r"(?-u:\b)(sk-ant-(?:api|admin)[0-9]{2}-[0-9A-Za-z_-]{20,})",
    // The value of one of the `headers!`: its JSON string, alone or first in a
    // list as Go's `http.Header` marshals it, or as an object's `value` beside
    // its `name`, as a probe's `httpHeaders` hold it; the same escaped inside
    // a JSON string; in a Python dict's repr; and after `:` or `=` within the
    // line, inside its quotes or to the line's end, but a mask to its own end,
    // so that a line of many is read once.
    concat!(
        r#""(?i:"#,
        headers!(),
        r#")"\s*:\s*(?:\[\s*)?"([^"\r\n]+)""#
    ),
    concat!(
        r#""name"\s*:\s*"(?i:"#,
        headers!(),
        r#")"\s*,\s*"value"\s*:\s*"([^"\r\n]+)""#
    ),
    concat!(
        r#"\\"(?i:"#,
        headers!(),
        r#")\\"[ \t]*:[ \t]*(?:\[[ \t]*)?\\"((?:[^"\\\r\n]|\\[^"\r\n])+)\\""#
    ),
    concat!(r"'(?i:", headers!(), r")'\s*:\s*(?:\[\s*)?'([^'\r\n]+)'"),
    concat!(
        r"(?-u:\b)(?i:",
        headers!(),
        r#")[ \t]*[:=][ \t]*"([^"\r\n]+)""#
    ),
    concat!(
        r"(?-u:\b)(?i:",
        headers!(),
        r")[ \t]*[:=][ \t]*'([^'\r\n]+)'"
    ),
    concat!(
        r"(?-u:\b)(?i:",
        headers!(),
        r")[ \t]*[:=][ \t]*(<[0-9]+ bytes>|[^\r\n]+)"
    ),
    // A URL's `user:password`, RFC 3986 section 3.2.1, the user perhaps empty,
    // to the last `@` before the authority ends at `/`, `?` or `#` (section
    // 3.2), as Go's `parseAuthority` takes it, go1.25.5 `net/url/url.go` L593,
    // and without a `"`, so it ends with the JSON string it is in, while a
    // password written raw keeps its braces and brackets.
    r#"(?-u:\b)[A-Za-z][A-Za-z0-9+.-]*://([^\s:/?#"]*:[^\s/?#"]+)@"#,
];

static FOUND: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(&FORMATS.join("|")).expect("the formats compile"));

/// Masks each credential the texts of `value` hold, whatever field holds
/// them, as its size, `<N bytes>`, and says how many it masked. A mask stays,
/// whatever follows it.
pub fn mask_credentials(value: &mut Value) -> usize {
    match value {
        Value::String(text) => mask_text(text),
        Value::Array(items) => items.iter_mut().map(mask_credentials).sum(),
        Value::Object(map) => {
            mask_header(map) + map.values_mut().map(mask_credentials).sum::<usize>()
        }
        Value::Null | Value::Bool(_) | Value::Number(_) => 0,
    }
}

fn mask_text(text: &mut String) -> usize {
    let mut masked = String::new();
    let (mut from, mut at, mut found) = (0, 0, 0);
    while let Some(captures) = FOUND.captures_at(text, at) {
        let credential = captures
            .iter()
            .skip(1)
            .flatten()
            .next()
            .expect("each format captures what it masks");
        if let Some(end) = first_mask(credential.as_str()) {
            at = credential.start() + end;
            continue;
        }
        masked.push_str(&text[from..credential.start()]);
        masked.push_str(&mask(credential.len() as u64));
        from = credential.end();
        at = from;
        found += 1;
    }
    if found > 0 {
        masked.push_str(&text[from..]);
        *text = masked;
    }
    found
}

/// Masks as its size the string `value` of `object` where its `name` is one
/// of the `headers!` in any case, as a probe's `httpHeaders` hold a header
/// (`HTTPHeader`, kubernetes v1.37.2 `staging/src/k8s.io/api/core/v1/types.go`
/// L2810-L2816), and says how many it masked.
fn mask_header(object: &mut Map<String, Value>) -> usize {
    let Some(size) = header_value(object).map(str::len) else {
        return 0;
    };
    object.insert("value".to_owned(), Value::String(mask(size as u64)));
    1
}

fn header_value(object: &Map<String, Value>) -> Option<&str> {
    let name = object.get("name")?.as_str()?;
    let value = object.get("value")?.as_str()?;
    let named = headers!()
        .split('|')
        .any(|header| name.eq_ignore_ascii_case(header));
    (named && !value.is_empty() && !is_mask(value)).then_some(value)
}

/// The values of headers that objects hold beside their names. What is said of
/// such an object may show a value without its name, by which alone the scan
/// knows it, so these are masked there by what they are. It has no `Debug`, as
/// it would print them.
#[derive(Default)]
pub struct HeaderValues(BTreeSet<String>);

impl HeaderValues {
    /// Adds those that `value` holds at any depth.
    pub fn read(&mut self, value: &Value) {
        match value {
            Value::Array(items) => items.iter().for_each(|item| self.read(item)),
            Value::Object(map) => {
                self.0.extend(header_value(map).map(str::to_owned));
                map.values().for_each(|value| self.read(value));
            }
            Value::Null | Value::Bool(_) | Value::Number(_) | Value::String(_) => {}
        }
    }

    /// Masks each in the texts of `said`, where it is the whole text or, but
    /// for one too short to be told from the words around it, a token of it.
    pub fn mask(&self, said: &mut Value) {
        if self.0.is_empty() {
            return;
        }
        match said {
            Value::String(text) if self.0.contains(text) => *text = mask(text.len() as u64),
            Value::String(text) => {
                let tokens: Vec<_> = self
                    .0
                    .iter()
                    .filter(|value| value.chars().count() >= SHORTEST_TOKEN)
                    .collect();
                *text = whole_tokens_replaced(text, &tokens, |at| mask(tokens[at].len() as u64));
            }
            Value::Array(items) => items.iter_mut().for_each(|item| self.mask(item)),
            Value::Object(map) => map.values_mut().for_each(|value| self.mask(value)),
            Value::Null | Value::Bool(_) | Value::Number(_) => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn masked(text: &str) -> (String, usize) {
        let mut text = text.to_owned();
        let found = mask_text(&mut text);
        let once = text.clone();
        assert_eq!((mask_text(&mut text), &text), (0, &once), "a second scan");
        (text, found)
    }

    #[test]
    fn each_format_has_one_group() {
        assert_eq!(FOUND.captures_len(), FORMATS.len() + 1);
    }

    #[test]
    fn each_format_is_masked_as_its_size_and_what_frames_it_stays() {
        let jwt = "eyJhbGciOiJSUzI1NiIsImtpZCI6IjEifQ.eyJzdWIiOiJzeXN0ZW06c2VydmljZWFjY291bnQ6YTpiIn0.c2lnbmF0dXJl";
        let pem = "-----BEGIN EC PRIVATE KEY-----\nMHcCAQEEIBJ6\n-----END EC PRIVATE KEY-----";
        let openai = format!("sk-proj-{}T3BlbkFJ{}", "a".repeat(58), "b".repeat(58));
        let anthropic = format!("sk-ant-api03-{}AA", "c".repeat(93));
        let cases = [
            (
                format!("key: |\n{pem}\nend"),
                "key: |\n<72 bytes>\nend".to_owned(),
            ),
            (
                "-----BEGIN RSA PRIVATE KEY-----\nMIIEpAIBAAKCAQEA".to_owned(),
                "<48 bytes>".to_owned(),
            ),
            (
                "    client-key-data: LS0tLS1CRUdJTiBFQyBQUklWQVRFIEtFWS0tLS0tCg\ncontexts:\n- name: a"
                    .to_owned(),
                "    client-key-data: <42 bytes>\ncontexts:\n- name: a".to_owned(),
            ),
            (format!("token {jwt}."), "token <95 bytes>.".to_owned()),
            (
                "id AKIAIOSFODNN7EXAMPLE,".to_owned(),
                "id <20 bytes>,".to_owned(),
            ),
            (
                format!("git ghp_{} done", "Z".repeat(36)),
                "git <40 bytes> done".to_owned(),
            ),
            (
                format!("{}=1", format_args!("github_pat_{}", "x".repeat(82))),
                "<93 bytes>=1".to_owned(),
            ),
            (
                format!("CI_TOKEN=glpat-{}", "Q".repeat(20)),
                "CI_TOKEN=<26 bytes>".to_owned(),
            ),
            (
                "slack xoxb-1234567890-0987654321-abcdefghijkl".to_owned(),
                "slack <39 bytes>".to_owned(),
            ),
            (
                "https://hooks.slack.com/services/T00000000/B00000000/XXXXXXXXXXXXXXXXXXXXXXXX"
                    .to_owned(),
                "https://hooks.slack.com/<53 bytes>".to_owned(),
            ),
            (
                format!("key=AIza{}", "Y".repeat(35)),
                "key=<39 bytes>".to_owned(),
            ),
            (format!("OPENAI={openai}"), "OPENAI=<132 bytes>".to_owned()),
            (format!("{anthropic}\n"), "<108 bytes>\n".to_owned()),
            (
                "GET /api\nAuthorization: Bearer abc.def\nAccept: */*".to_owned(),
                "GET /api\nAuthorization: <14 bytes>\nAccept: */*".to_owned(),
            ),
            (
                r#"{"headers": {"X-Api-Key": "k3y", "Accept": "json"}}"#.to_owned(),
                r#"{"headers": {"X-Api-Key": "<3 bytes>", "Accept": "json"}}"#.to_owned(),
            ),
            (
                "postgres://admin:hunter22@db:5432/app".to_owned(),
                "postgres://<14 bytes>@db:5432/app".to_owned(),
            ),
            (
                "redis://:hunter22@cache".to_owned(),
                "redis://<9 bytes>@cache".to_owned(),
            ),
            (
                "postgres://app:p@ssw0rd-x@db:5432/app".to_owned(),
                "postgres://<14 bytes>@db:5432/app".to_owned(),
            ),
            (
                "https://me@corp.example:token@git.example/x.git".to_owned(),
                "https://<21 bytes>@git.example/x.git".to_owned(),
            ),
            (
                r#"{"url":"postgres://app:p@ss@db/app","email":"ops@example.com"}"#.to_owned(),
                r#"{"url":"postgres://<8 bytes>@db/app","email":"ops@example.com"}"#.to_owned(),
            ),
            (
                "redis://:p[ss]@redis:6379/0".to_owned(),
                "redis://<6 bytes>@redis:6379/0".to_owned(),
            ),
            (
                "postgres://app:{s3cret}@db:5432/app".to_owned(),
                "postgres://<12 bytes>@db:5432/app".to_owned(),
            ),
        ];
        for (text, expected) in cases {
            assert_eq!(masked(&text), (expected, 1), "{text}");
        }
        let (both, found) = masked(&format!("{jwt} {jwt}"));
        assert_eq!((both.as_str(), found), ("<95 bytes> <95 bytes>", 2));
    }

    #[test]
    fn a_header_s_value_is_masked_in_each_shape_a_log_writes_it() {
        for (text, expected) in [
            (
                r#"{"Authorization":["Bearer t0k"],"Accept":["*/*"]}"#,
                r#"{"Authorization":["<10 bytes>"],"Accept":["*/*"]}"#,
            ),
            (
                "\"x-api-key\": [\n    \"k3y\"\n  ]",
                "\"x-api-key\": [\n    \"<3 bytes>\"\n  ]",
            ),
            (
                r#"{"name":"Authorization","value":"Bearer t0k"},{"name":"Accept"}"#,
                r#"{"name":"Authorization","value":"<10 bytes>"},{"name":"Accept"}"#,
            ),
            (
                r#"msg="{\"Authorization\":\"Bearer t0k\",\"Accept\":\"*/*\"}""#,
                r#"msg="{\"Authorization\":\"<10 bytes>\",\"Accept\":\"*/*\"}""#,
            ),
            (
                r#"{\"X-Auth-Token\":[\"t0k\\nen\"]}"#,
                r#"{\"X-Auth-Token\":[\"<8 bytes>\"]}"#,
            ),
            (
                "{'Authorization': 'Bearer t0k', 'Accept': '*/*'}",
                "{'Authorization': '<10 bytes>', 'Accept': '*/*'}",
            ),
            (
                r#"level=info authorization="Bearer t0k" path=/x"#,
                r#"level=info authorization="<10 bytes>" path=/x"#,
            ),
            (
                "requests: Authorization='Bearer t0k' sent",
                "requests: Authorization='<10 bytes>' sent",
            ),
            (
                "GET /x?x-api-key=k3y&page=2\nok",
                "GET /x?x-api-key=<10 bytes>\nok",
            ),
            (
                "map[Accept:[*/*] Authorization:[Bearer t0k]]",
                "map[Accept:[*/*] Authorization:<13 bytes>",
            ),
        ] {
            assert_eq!(masked(text), (expected.to_owned(), 1), "{text}");
        }
    }

    #[test]
    fn a_header_s_value_beside_its_name_is_masked_and_no_other_value() {
        let object = |name: &str, value: Value| {
            let Value::Object(object) = json!({"name": name, "value": value}) else {
                unreachable!();
            };
            object
        };
        let mut probe = object("authorization", Value::from("Bearer t0k"));
        assert_eq!(mask_header(&mut probe), 1);
        assert_eq!(mask_header(&mut probe), 0);
        assert_eq!(probe["value"], "<10 bytes>");
        for mut other in [
            object("Accept", Value::from("*/*")),
            object("X-Api-Key", Value::from(1)),
            object("authorization-mode", Value::from("Webhook")),
        ] {
            let before = other.clone();
            assert_eq!(mask_header(&mut other), 0);
            assert_eq!(other, before);
        }
    }

    #[test]
    fn a_credential_is_masked_in_any_object_s_texts() {
        let object = |key: &str, header: &str| {
            json!({
                "note": [key, null, true, 1],
                "probe": {"httpHeaders": [
                    {"name": "Authorization", "value": header},
                    {"name": "Accept", "value": "*/*"},
                ]},
            })
        };
        let mut read = object("id AKIAIOSFODNN7EXAMPLE", "Bearer t0k");
        assert_eq!(mask_credentials(&mut read), 2);
        assert_eq!(read, object("id <20 bytes>", "<10 bytes>"));
    }

    #[test]
    fn a_mask_stays_whatever_follows_it_and_what_follows_is_scanned() {
        for (text, left) in [
            ("Authorization: <13 bytes> (retrying)", None),
            (
                "Authorization: <13 bytes> to postgres://a:b@db",
                Some(("Authorization: <13 bytes> to postgres://<3 bytes>@db", 1)),
            ),
        ] {
            let (shown, found) = left.unwrap_or((text, 0));
            assert_eq!(masked(text), (shown.to_owned(), found));
        }
    }

    #[test]
    fn a_header_s_value_is_masked_in_what_is_said_of_its_object() {
        let mut values = HeaderValues::default();
        values.read(&json!([
            { "name": "Authorization", "value": "Bearer s3cret" },
            { "env": [{ "name": "X_NOTE", "value": "kept" }, { "name": "x-api-key", "value": "on" }] },
        ]));
        let mut said = json!({
            "label": "AUTHORIZATION",
            "value": "Bearer s3cret",
            "text": ["denied: \"Bearer s3cret\"", "Bearer s3crets", "kept", "on", "turned on"],
        });
        values.mask(&mut said);
        assert_eq!(
            said,
            json!({
                "label": "AUTHORIZATION",
                "value": "<13 bytes>",
                "text": ["denied: \"<13 bytes>\"", "Bearer s3crets", "kept", "<2 bytes>", "turned on"],
            })
        );
    }

    #[test]
    fn a_long_line_of_masks_is_read_once() {
        let text = "authorization=<1 bytes> ".repeat(8_000);
        let started = std::time::Instant::now();
        assert_eq!(masked(&text), (text.clone(), 0));
        assert_eq!(crate::masks(&Value::String(text)), 8_000);
        assert_eq!(crate::masks(&Value::String("<".repeat(400_000))), 0);
        assert!(started.elapsed() < std::time::Duration::from_secs(10));
    }

    #[test]
    fn what_kubernetes_writes_without_a_credential_stays() {
        for text in [
            "sk-learn-worker-7d9f8c6b5-x2k4p",
            "task-runner-abcdefghijklmnopqrstuvwxyz",
            "registry.k8s.io/pause@sha256:7031c1b283388d2c2e09b57badb803c05ebed362dc88d84b480cc47f72a21097",
            "c0a8f1e2-5b3d-4e6f-9a7b-1c2d3e4f5a6b",
            "authorization:\n  mode: Webhook\n  webhook:\n    cacheTTL: 0s",
            r#"{"authorization":{"mode":"Webhook"},"apiGroups":["authorization.k8s.io"]}"#,
            r#"{"name":"authorization","verbs":["get"]}"#,
            "--authorization-mode=Node,RBAC",
            "ssh://git@github.com/twigo/twigo.git",
            "http://10.96.0.1:443/api",
            "https://me@corp.example:8443/x@y",
            r#"[{"name":"REDIS","value":"redis://redis:6379"},{"name":"ADMIN_EMAIL","value":"ops@example.com"}]"#,
            r#"{"endpoint":"http://web:8080","image":"busybox@sha256:abc"}"#,
            r#"{"url":"http://a:b"},{"owner":"me@example.com"}"#,
            "eyJhbGciOiJSUzI1NiJ9 is a header alone",
            "the PEM block starts with BEGIN CERTIFICATE",
            "<8 bytes>",
        ] {
            assert_eq!(masked(text), (text.to_owned(), 0), "{text}");
        }
    }
}
