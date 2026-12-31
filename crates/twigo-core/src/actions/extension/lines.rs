//! What a write changes in an object, as the lines of YAML that change, each
//! under those that hold it.

use std::collections::HashMap;

use serde_json::Value;
use similar::{Algorithm, DiffTag, capture_diff_slices};
use twigo_ipc::{ChangedLine, LineMark};

/// The lines that differ between `live`, null for an object still to be made,
/// and `result`, with the lines that say where they are.
pub(super) fn changed(live: &Value, result: &Value) -> Vec<ChangedLine> {
    let (live, result) = (yaml(live), yaml(result));
    let mut known = HashMap::new();
    let live = Side::of(&live, &mut known);
    let result = Side::of(&result, &mut known);
    let mut drawn: Vec<Drawn<'_>> = Vec::new();
    // Where each side's lines came to stand among them.
    let (mut lived, mut resulted) = (Vec::new(), Vec::new());
    for change in capture_diff_slices(Algorithm::Myers, &live.ids, &result.ids) {
        let (old, new) = (change.old_range(), change.new_range());
        if change.tag() == DiffTag::Equal {
            for (old, new) in old.zip(new) {
                let holders = [live.holder(old, &lived), result.holder(new, &resulted)];
                lived.push(drawn.len());
                resulted.push(drawn.len());
                drawn.push(Drawn::new(LineMark::Kept, live.lines[old], holders, &drawn));
            }
            continue;
        }
        for old in old {
            let holders = [live.holder(old, &lived), None];
            lived.push(drawn.len());
            drawn.push(Drawn::new(
                LineMark::Removed,
                live.lines[old],
                holders,
                &drawn,
            ));
        }
        for new in new {
            let holders = [None, result.holder(new, &resulted)];
            resulted.push(drawn.len());
            drawn.push(Drawn::new(
                LineMark::Added,
                result.lines[new],
                holders,
                &drawn,
            ));
        }
    }
    for at in (0..drawn.len()).rev() {
        if drawn[at].shown {
            for holder in drawn[at].holders.into_iter().flatten() {
                drawn[holder].shown = true;
            }
        }
    }
    drawn
        .into_iter()
        .filter(|line| line.shown)
        .map(|line| ChangedLine {
            mark: line.mark,
            text: twigo_extension::shown(line.text).into_owned(),
        })
        .collect()
}

/// The object as YAML, and nothing for null, which is none.
fn yaml(object: &Value) -> String {
    if object.is_null() {
        return String::new();
    }
    let options = serde_saphyr::ser_options! {
        // Under their key, so that a line's indentation says what holds it.
        compact_list_indent: false,
        folded_wrap_chars: usize::MAX,
    };
    serde_saphyr::to_string_with_options(object, options).expect("JSON is YAML")
}

/// One object's lines.
struct Side<'a> {
    lines: Vec<&'a str>,
    /// The place of the line that holds each.
    holders: Vec<Option<usize>>,
    /// The same for two lines, of either side, where all that hold them are
    /// the same too: `replicas: 1` of one field is not that of another.
    ids: Vec<usize>,
}

impl<'a> Side<'a> {
    fn of(yaml: &'a str, known: &mut HashMap<(Option<usize>, &'a str), usize>) -> Self {
        let mut side = Self {
            lines: Vec::new(),
            holders: Vec::new(),
            ids: Vec::new(),
        };
        // The lines that hold the next one, with their indentation.
        let mut open: Vec<(usize, usize)> = Vec::new();
        for (at, line) in yaml.lines().enumerate() {
            let indent = line.len() - line.trim_start_matches(' ').len();
            // An empty line is of the text it stands in.
            if !line.is_empty() {
                while open.last().is_some_and(|(held, _)| *held >= indent) {
                    open.pop();
                }
            }
            let holder = open.last().map(|(_, holder)| *holder);
            let next = known.len();
            let id = *known
                .entry((holder.map(|holder| side.ids[holder]), line))
                .or_insert(next);
            side.lines.push(line);
            side.holders.push(holder);
            side.ids.push(id);
            if !line.is_empty() {
                open.push((indent, at));
            }
        }
        side
    }

    /// Where the holder of the line at `line` came to stand, by where each of
    /// this side's lines did.
    fn holder(&self, line: usize, stand: &[usize]) -> Option<usize> {
        self.holders[line].map(|holder| stand[holder])
    }
}

/// A line of the two sides put together.
struct Drawn<'a> {
    mark: LineMark,
    text: &'a str,
    holders: [Option<usize>; 2],
    shown: bool,
}

impl<'a> Drawn<'a> {
    /// A line that changes is shown, and one that stays under a line that
    /// changes, which would otherwise read as empty.
    fn new(
        mark: LineMark,
        text: &'a str,
        holders: [Option<usize>; 2],
        before: &[Drawn<'_>],
    ) -> Self {
        let shown =
            mark != LineMark::Kept || holders.iter().flatten().any(|holder| before[*holder].shown);
        Self {
            mark,
            text,
            holders,
            shown,
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    fn drawn(live: &Value, result: &Value) -> String {
        changed(live, result)
            .iter()
            .map(|line| {
                let mark = match line.mark {
                    LineMark::Kept => ' ',
                    LineMark::Removed => '-',
                    LineMark::Added => '+',
                };
                format!("{mark} {}\n", line.text)
            })
            .collect()
    }

    #[test]
    fn a_change_stands_under_the_fields_that_hold_it_and_nothing_else_does() {
        let live = json!({
            "kind": "Widget",
            "metadata": { "name": "web", "labels": { "app": "web" } },
            "spec": {
                "paused": false,
                "parts": [
                    { "name": "a", "size": 1 },
                    { "name": "b", "size": 1, "tags": ["x", "z"] },
                ],
            },
        });
        let mut result = live.clone();
        result["spec"]["paused"] = json!(true);
        result["spec"]["parts"][1]["size"] = json!(2);
        result["spec"]["parts"][1]["tags"] = json!(["x"]);
        assert_eq!(
            drawn(&live, &result),
            [
                "  spec:\n",
                "    parts:\n",
                "      - name: b\n",
                "-       size: 1\n",
                "+       size: 2\n",
                "        tags:\n",
                "-         - z\n",
                "-   paused: false\n",
                "+   paused: true\n",
            ]
            .concat()
        );
        assert_eq!(drawn(&live, &live), "");
    }

    #[test]
    fn a_field_that_moves_under_another_is_shown_whole_on_both_sides() {
        let live = json!({ "a": { "lit": true, "size": 1 }, "z": 1 });
        let result = json!({ "b": { "lit": true, "size": 1 }, "z": 1 });
        assert_eq!(
            drawn(&live, &result),
            "- a:\n-   lit: true\n-   size: 1\n+ b:\n+   lit: true\n+   size: 1\n"
        );
    }

    #[test]
    fn a_new_item_is_never_shown_without_what_it_holds() {
        let live = json!({ "parts": [{ "a": 1, "b": 2 }] });
        let result = json!({ "parts": [{ "a": 1, "c": 3 }, { "a": 1, "b": 2 }] });
        let lines = drawn(&live, &result);
        let item = lines.rfind("- a: 1").unwrap();
        assert!(lines[item..].contains("b: 2"), "{lines}");
        assert!(lines.contains("c: 3"), "{lines}");
    }

    #[test]
    fn a_new_object_is_whole_and_its_texts_keep_their_lines() {
        let made = json!({ "kind": "Note", "text": "one\n\ntwo\n", "lit": "true" });
        assert_eq!(
            drawn(&Value::Null, &made),
            "+ kind: Note\n+ lit: \"true\"\n+ text: |\n+   one\n+ \n+   two\n"
        );
    }

    #[test]
    fn a_character_that_does_not_show_is_its_escape() {
        let made = json!({ "a\u{200b}": "v1\u{202e}", "text": "one\tb\u{2066}\ntwo\n", "z": "\r\u{2028}" });
        assert_eq!(
            drawn(&Value::Null, &made),
            [
                "+ a\\u{200b}: v1\\u{202e}\n",
                "+ text: |\n",
                "+   one\tb\\u{2066}\n",
                "+   two\n",
                "+ z: \"\\r\\L\"\n",
            ]
            .concat()
        );
    }
}
