//! The most characters of one result an agent's client takes, counted in
//! the JSON the MCP server sends it: a list over them loses its last items
//! and a log its oldest entries, each saying so, and one object over them
//! is refused, naming the arguments that make it smaller. Each read ends
//! here as JSON, so every result has the credentials in its texts masked
//! first ([`mask_credentials`]), and its call counts the masks of what goes out.
//! A list's items are masked and measured from the end it keeps, and none
//! past the first that does not fit.

use std::io;

use serde::Serialize;
use serde_json::Value;
use twigo_ipc::mcp::{LogBound, LogEntry, Truncated};
use twigo_ipc::{ErrorCode, IpcError};
use twigo_redact::mask_credentials;

const CAP: usize = 40_000;

/// What narrows a log that is over the cap.
const NARROW_LOGS: &[&str] = &["sinceSeconds", "sinceTime", "level", "filter", "container"];

/// `result` as the JSON an agent reads.
pub(super) fn json(result: impl Serialize) -> Value {
    serde_json::to_value(result).expect("a result serializes as JSON")
}

/// `result` where it is within the cap, else `mcp.too-large` naming
/// `narrow_with`.
pub(super) fn whole(
    masked: &mut usize,
    mut result: Value,
    narrow_with: &[&str],
) -> Result<Value, IpcError> {
    *masked += mask_credentials(&mut result);
    match size(&result, CAP) {
        Some(_) => Ok(result),
        None => Err(too_large(narrow_with)),
    }
}

/// `frame` with the first of `items` that keep it within the cap in its
/// list `field`, the rest left out and its `truncated` saying how many it
/// returned and `narrow_with`; `mcp.too-large` where not even none of them
/// does.
pub(super) fn first<I: Serialize>(
    masked: &mut usize,
    frame: impl Serialize,
    field: &'static str,
    items: impl IntoIterator<Item = I>,
    narrow_with: &[&str],
) -> Result<Value, IpcError> {
    let mut fit = Fit::first(frame, field, narrow_with);
    for item in items {
        if !fit.holds(measured(json(item))) {
            break;
        }
    }
    fit.end(masked)
}

/// `frame` with the newest of `entries` that keep it within the cap, the
/// oldest left out and its bounds saying `cap`; `mcp.too-large` where not
/// even none of them does.
pub(super) fn newest(
    masked: &mut usize,
    frame: impl Serialize,
    entries: impl DoubleEndedIterator<Item = LogEntry>,
) -> Result<Value, IpcError> {
    let mut fit = Fit::new(frame, "entries", Cut::Bounds);
    for entry in entries.rev() {
        if !fit.holds(measured(json(entry))) {
            break;
        }
    }
    fit.end(masked)
}

/// What a list's `truncated` says where the cap cuts it.
enum Cut {
    /// How many it returned, `narrow_with` and the cap.
    Count(Vec<String>),
    /// Its bounds with `cap` among them; its items kept from the end.
    Bounds,
}

impl Cut {
    fn count(narrow_with: &[&str]) -> Self {
        Cut::Count(narrow_with.iter().map(|&name| name.to_owned()).collect())
    }

    /// `frame`'s `truncated` where the cap kept `returned` of its items.
    fn mark(&self, frame: &mut Value, returned: usize) {
        match self {
            Cut::Count(narrow_with) => {
                frame["truncated"] = json(Truncated {
                    returned: returned as u32,
                    narrow_with: narrow_with.clone(),
                    cap: Some(CAP as u32),
                });
            }
            Cut::Bounds => {
                if let Value::Array(bounds) = &mut frame["truncated"] {
                    bounds.push(json(LogBound::Cap));
                }
            }
        }
    }
}

/// An item of a list result as the cap takes it: masked, with the masks
/// it holds, and measured, past the cap at most.
pub(super) struct Measured {
    item: Value,
    masks: usize,
    size: usize,
}

/// `item` masked and measured.
pub(super) fn measured(mut item: Value) -> Measured {
    let masks = mask_credentials(&mut item);
    let size = size(&item, CAP).unwrap_or(CAP + 1);
    Measured { item, masks, size }
}

impl Measured {
    /// It, counting also the masks its item held before the cap's.
    pub(super) fn counting(mut self, masks: usize) -> Self {
        self.masks += masks;
        self
    }
}

/// A list result filled from the end it keeps, each item masked and
/// measured as it comes, which a read stops reading once it takes no more.
pub(super) struct Fit {
    /// The result without its items, its texts masked.
    frame: Value,
    field: &'static str,
    cut: Cut,
    /// The masks of the frame.
    framing: usize,
    /// The frame's characters as it is.
    whole: usize,
    /// The frame's characters where the cap cut it, a count of none.
    marked: usize,
    /// The items taken, masked, in the order they are kept, with the masks
    /// of each.
    items: Vec<(Value, usize)>,
    /// The characters of the items taken, with a comma between each two.
    joined: usize,
    /// The most of the items taken that the result holds where the cap cuts
    /// it.
    cut_at: Option<usize>,
}

impl Fit {
    /// A result `frame` whose list `field` holds its first items, which the
    /// cap cuts to the first that fit, its `truncated` then saying how many
    /// it returned and `narrow_with`.
    pub(super) fn first(frame: impl Serialize, field: &'static str, narrow_with: &[&str]) -> Self {
        Self::new(frame, field, Cut::count(narrow_with))
    }

    fn new(frame: impl Serialize, field: &'static str, cut: Cut) -> Self {
        let mut frame = json(frame);
        let framing = mask_credentials(&mut frame);
        let mut marked = frame.clone();
        cut.mark(&mut marked, 0);
        let mut fit = Fit {
            whole: size(&frame, usize::MAX).expect("a size without a bound"),
            marked: size(&marked, usize::MAX).expect("a size without a bound"),
            frame,
            field,
            cut,
            framing,
            items: Vec::new(),
            joined: 0,
            cut_at: None,
        };
        fit.cut_at = fit.cut_holds().then_some(0);
        fit
    }

    /// Says in the frame's `truncated` what a read's limit cut, once the read
    /// knows: none until then, the least it can say, which the items taken
    /// were weighed with.
    pub(super) fn limited(&mut self, truncated: Option<Truncated>) {
        let mut truncated = json(truncated);
        self.framing += mask_credentials(&mut truncated);
        self.frame["truncated"] = truncated;
        self.whole = size(&self.frame, usize::MAX).expect("a size without a bound");
    }

    /// Takes the next item from the end the result keeps; false once no
    /// item after it can be kept, so its reader reads no more.
    pub(super) fn holds(&mut self, measured: Measured) -> bool {
        let Measured { item, masks, size } = measured;
        self.joined += size + usize::from(!self.items.is_empty());
        self.items.push((item, masks));
        let cut_holds = self.cut_holds();
        if cut_holds {
            self.cut_at = Some(self.items.len());
        }
        cut_holds || self.whole + self.joined <= CAP
    }

    /// Whether the items taken fit where the cap cuts the result, the count
    /// of them in its `truncated`.
    fn cut_holds(&self) -> bool {
        let digits = match self.cut {
            Cut::Count(_) => self
                .items
                .len()
                .checked_ilog10()
                .map_or(0, |digits| digits as usize),
            Cut::Bounds => 0,
        };
        self.marked + digits + self.joined <= CAP
    }

    /// The result, with the masks of what it holds counted in `masked`:
    /// every item taken where they fit with the frame as it is, else the
    /// most that fit where the cap cuts it, which are fewer, as what the cap
    /// writes in `truncated` is longer than what a read writes there;
    /// `mcp.too-large` where not even none of them does.
    pub(super) fn end(mut self, masked: &mut usize) -> Result<Value, IpcError> {
        if self.whole + self.joined > CAP {
            let kept = self.cut_at.ok_or_else(|| self.too_large())?;
            self.items.truncate(kept);
            self.cut.mark(&mut self.frame, kept);
        }
        *masked += self.framing + self.items.iter().map(|(_, masks)| masks).sum::<usize>();
        let mut items: Vec<Value> = self.items.into_iter().map(|(item, _)| item).collect();
        if let Cut::Bounds = self.cut {
            items.reverse();
        }
        self.frame[self.field] = Value::Array(items);
        Ok(self.frame)
    }

    fn too_large(&self) -> IpcError {
        match &self.cut {
            Cut::Count(narrow_with) => {
                let names: Vec<&str> = narrow_with.iter().map(String::as_str).collect();
                too_large(&names)
            }
            Cut::Bounds => too_large(NARROW_LOGS),
        }
    }
}

fn too_large(narrow_with: &[&str]) -> IpcError {
    let message = if narrow_with.is_empty() {
        format!(
            "the result is over {CAP} characters, and no argument of this tool makes it smaller"
        )
    } else {
        let names: Vec<String> = narrow_with.iter().map(|name| format!("`{name}`")).collect();
        format!(
            "the result is over {CAP} characters; narrow the read with {}",
            names.join(", ")
        )
    };
    IpcError::new(ErrorCode::McpTooLarge, message)
}

/// Its characters as JSON, none where they are past `most`: the writer
/// stops there.
fn size(value: &Value, most: usize) -> Option<usize> {
    counted(value, most, false)
}

/// Its bytes as JSON, none where they are past `most`: the writer stops
/// there.
pub(super) fn bytes(value: &Value, most: usize) -> Option<usize> {
    counted(value, most, true)
}

fn counted(value: &Value, most: usize, bytes: bool) -> Option<usize> {
    let mut counted = Counted {
        count: 0,
        most,
        bytes,
    };
    serde_json::to_writer(&mut counted, value).ok()?;
    Some(counted.count)
}

/// Counts the bytes of the UTF-8 written to it, or its characters, each the
/// one byte that does not continue a character, and fails once they are
/// past `most`.
struct Counted {
    count: usize,
    most: usize,
    bytes: bool,
}

impl io::Write for Counted {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        self.count += if self.bytes {
            bytes.len()
        } else {
            bytes.iter().filter(|&&byte| byte & 0xC0 != 0x80).count()
        };
        if self.count > self.most {
            return Err(io::Error::other("past the cap"));
        }
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::collections::BTreeSet;

    use serde_json::{Map, json};
    use twigo_ipc::mcp::{
        AccessAnswer, AccessCheck, AccessResult, Answer, ContextEntry, ContextsResult,
        DescribeResult, Event, EventsResult, GetResult, GrantEntry, Header, ListResult, ListRow,
        LogsResult, Regarding, SchemaField, SchemaResult,
    };
    use twigo_ipc::{Level, Mode, Namespaces, ObjectEvent};

    use super::*;

    const KEY: &str = "AKIAIOSFODNN7EXAMPLE";

    fn chars(value: &Value) -> usize {
        value.to_string().chars().count()
    }

    /// The items `fit` keeps of `items`, masked, from the start, or from the
    /// end where `cut` pushes a bound: all where they fit, else the most of
    /// all but one with `truncated` as `cut` says it, each count tried.
    fn most(frame: &Value, items: &[Value], cut: &Cut) -> Option<Vec<Value>> {
        let mut items = items.to_vec();
        for item in &mut items {
            mask_credentials(item);
        }
        if let Cut::Bounds = cut {
            items.reverse();
        }
        let result = |kept: usize, marked: bool| {
            let mut result = frame.clone();
            if marked {
                cut.mark(&mut result, kept);
            }
            let mut kept = items[..kept].to_vec();
            if let Cut::Bounds = cut {
                kept.reverse();
            }
            result["items"] = Value::Array(kept);
            result
        };
        if chars(&result(items.len(), false)) <= CAP {
            return Some(result(items.len(), false)["items"].as_array()?.clone());
        }
        (0..items.len())
            .take_while(|&kept| chars(&result(kept, true)) <= CAP)
            .last()
            .map(|kept| result(kept, true)["items"].as_array().unwrap().clone())
    }

    #[test]
    fn a_list_keeps_the_most_items_that_fit_from_the_end_it_keeps_and_counts_their_masks() {
        let mut sizes: Vec<usize> = (390..=405).chain(3_990..=4_005).collect();
        sizes.extend([1, 39_960, 40_000, 50_000]);
        for size in sizes {
            for count in [0, 1, 2, 9, 10, 11, 101, 120] {
                let items: Vec<Value> = (0..count)
                    .map(|index| json!({"text": format!("é {KEY} {}", "x".repeat(size + index % 3))}))
                    .collect();
                for cut in [Cut::count(&["limit"]), Cut::Bounds] {
                    let frame = match cut {
                        Cut::Count(_) => json!({"items": [], "truncated": null}),
                        Cut::Bounds => json!({"items": [], "truncated": ["limit"]}),
                    };
                    let wanted = most(&frame, &items, &cut);
                    let mut fit = Fit::new(&frame, "items", cut);
                    let walk: Box<dyn Iterator<Item = &Value>> = match fit.cut {
                        Cut::Count(_) => Box::new(items.iter()),
                        Cut::Bounds => Box::new(items.iter().rev()),
                    };
                    for item in walk {
                        if !fit.holds(measured(item.clone())) {
                            break;
                        }
                    }
                    let mut masked = 0;
                    match (fit.end(&mut masked), wanted) {
                        (Ok(read), Some(wanted)) => {
                            assert!(chars(&read) <= CAP, "{size} {count}");
                            assert_eq!(
                                read["items"].as_array().unwrap(),
                                &wanted,
                                "{size} {count}"
                            );
                            assert_eq!(masked, wanted.len(), "{size} {count}");
                        }
                        (Err(error), None) => assert_eq!(error.code, ErrorCode::McpTooLarge),
                        (read, wanted) => panic!("{size} {count}: {read:?} {wanted:?}"),
                    }
                }
            }
        }
    }

    #[test]
    fn a_list_the_cap_cuts_counts_the_digits_of_how_many_it_returned() {
        for kept in [9, 10, 99, 100] {
            let items: Vec<Value> = (0..kept + 5)
                .map(|_| json!("x".repeat((CAP - 200) / kept - 3)))
                .collect();
            let unpadded = json!({"items": [], "pad": "", "truncated": null});
            let cut = Cut::count(&["limit"]);
            let mut exact = unpadded.clone();
            cut.mark(&mut exact, kept);
            exact["items"] = Value::Array(items[..kept].to_vec());
            let room = CAP - chars(&exact);
            for pad in room - 2..=room + 2 {
                let mut frame = unpadded.clone();
                frame["pad"] = json!("p".repeat(pad));
                let read = first(&mut 0, &frame, "items", &items, &["limit"]).unwrap();
                let wanted = most(&frame, &items, &cut).unwrap();
                let read = read["items"].as_array().unwrap();
                assert_eq!(read.len(), wanted.len(), "{kept} {pad}");
            }
        }
    }

    #[test]
    fn no_item_past_the_first_that_does_not_fit_is_masked_or_measured() {
        struct Seen<'a>(&'a Cell<usize>);

        impl Serialize for Seen<'_> {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                self.0.set(self.0.get() + 1);
                "x".repeat(1_000).serialize(serializer)
            }
        }

        let seen = Cell::new(0);
        let frame = json!({"items": [], "truncated": null});
        let items = (0..1_000).map(|_| Seen(&seen));
        let read = first(&mut 0, &frame, "items", items, &[]).unwrap();
        assert_eq!(seen.get(), read["items"].as_array().unwrap().len() + 1);
    }

    #[test]
    fn a_value_s_bytes_count_each_byte_of_a_character_and_its_size_the_character_once() {
        let value = json!("ü€");

        assert_eq!((bytes(&value, 7), bytes(&value, 6)), (Some(7), None));
        assert_eq!((size(&value, 4), size(&value, 3)), (Some(4), None));
    }

    #[test]
    fn a_whole_result_past_the_cap_is_refused_and_its_masks_counted() {
        let mut masked = 0;
        let within = json!({"text": format!("{KEY} {}", "x".repeat(CAP - 22))});
        assert_eq!(chars(&whole(&mut masked, within, &[]).unwrap()), CAP);
        assert_eq!(masked, 1);
        let past = json!({"text": "é".repeat(CAP)});
        let refused = whole(&mut masked, past, &["fields"]).unwrap_err();
        assert_eq!(refused.code, ErrorCode::McpTooLarge);
    }

    fn key() -> String {
        KEY.to_owned()
    }

    fn header() -> Header {
        Header {
            context: key(),
            environment: None,
            mode: Mode::ReadOnly,
            cluster: key(),
        }
    }

    fn truncated() -> Option<Truncated> {
        Some(Truncated {
            returned: 1,
            narrow_with: vec![key()],
            cap: None,
        })
    }

    fn masked(answer: impl Serialize, texts: usize) {
        let mut masked = 0;
        let shown = whole(&mut masked, json(answer), &[]).unwrap().to_string();
        assert_eq!(masked, texts);
        assert!(!shown.contains(KEY), "{shown}");
        assert_eq!(shown.matches("<20 bytes>").count(), texts, "{shown}");
    }

    #[test]
    fn every_text_of_every_answer_is_scanned() {
        masked(
            ContextsResult {
                contexts: vec![ContextEntry {
                    name: key(),
                    environment: None,
                    mode: Mode::Guarded,
                    cluster: Some(key()),
                    grant: Some(GrantEntry {
                        namespaces: Namespaces::Only(BTreeSet::from([key()])),
                        logs: true,
                        moved: false,
                    }),
                }],
                truncated: truncated(),
            },
            4,
        );
        masked(
            ListResult {
                header: header(),
                kind: key(),
                columns: vec![key()],
                rows: vec![ListRow {
                    namespace: Some(key()),
                    name: key(),
                    cells: vec![json!(KEY), json!(1)],
                    object: Some(Map::from_iter([("k".to_owned(), json!({"a": [KEY]}))])),
                }],
                truncated: truncated(),
            },
            9,
        );
        masked(
            GetResult {
                header: header(),
                object: Map::from_iter([("k".to_owned(), json!(KEY))]),
            },
            3,
        );
        masked(
            DescribeResult {
                header: header(),
                overview: Map::from_iter([("k".to_owned(), json!([KEY, null, true]))]),
            },
            3,
        );
        masked(
            EventsResult {
                header: header(),
                events: vec![Event {
                    regarding: Regarding {
                        kind: key(),
                        namespace: Some(key()),
                        name: key(),
                    },
                    event: ObjectEvent {
                        kind: key(),
                        reason: key(),
                        message: key(),
                        source: key(),
                        count: 1,
                        first: Some(key()),
                        last: Some(key()),
                        field_path: Some(key()),
                    },
                }],
                truncated: truncated(),
            },
            13,
        );
        masked(
            LogsResult {
                header: header(),
                entries: vec![LogEntry {
                    at: key(),
                    pod: key(),
                    container: key(),
                    level: Some(Level::Warn),
                    text: key(),
                }],
                pods: vec![key()],
                pods_total: 1,
                truncated: vec![LogBound::Cap],
            },
            7,
        );
        masked(
            SchemaResult {
                header: header(),
                kind: key(),
                api_version: key(),
                path: key(),
                r#type: key(),
                definition: Some(key()),
                description: Some(key()),
                fields: vec![SchemaField {
                    name: key(),
                    r#type: key(),
                    definition: Some(key()),
                    description: Some(key()),
                    required: false,
                    nested: false,
                }],
            },
            12,
        );
        masked(
            AccessResult {
                header: header(),
                checks: vec![AccessAnswer {
                    check: AccessCheck {
                        verb: key(),
                        kind: key(),
                        subresource: Some(key()),
                        namespace: Some(key()),
                        name: Some(key()),
                    },
                    answer: Answer::Allowed,
                }],
            },
            7,
        );
    }
}
