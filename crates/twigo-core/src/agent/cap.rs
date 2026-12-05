//! The most characters of one result an agent's client takes, counted in
//! the JSON the MCP server sends it: a list over them loses its last items
//! and a log its oldest entries, each saying so, and one object over them
//! is refused, naming the arguments that make it smaller. Each read ends
//! here, so every result has the credentials in its texts masked first
//! ([`Texts`]), and its call counts the masks of what goes out.

use serde::Serialize;
use twigo_ipc::mcp::{LogBound, LogsResult, Truncated};
use twigo_ipc::{ErrorCode, IpcError};

use super::Noted;
use super::scan::Texts;

const CAP: usize = 40_000;

/// What narrows a log that is over the cap.
const NARROW_LOGS: &[&str] = &["sinceSeconds", "sinceTime", "level", "filter", "container"];

/// `result` where it is within the cap, else `mcp.too-large` naming
/// `narrow_with`.
pub(super) fn whole<R: Serialize + Texts>(
    noted: &mut Noted,
    mut result: R,
    narrow_with: &[&str],
) -> Result<R, IpcError> {
    noted.masked += result.mask();
    if size(&result) <= CAP {
        Ok(result)
    } else {
        Err(too_large(narrow_with))
    }
}

/// `result` with the first of the items `items` reaches that keep it within
/// the cap, the rest left out and `truncated` saying how many it returned
/// and `narrow_with`; `mcp.too-large` where not even none of them does.
pub(super) fn first<R: Serialize + Texts, I: Serialize + Texts>(
    noted: &mut Noted,
    mut result: R,
    items: fn(&mut R) -> &mut Vec<I>,
    truncated: fn(&mut R) -> &mut Option<Truncated>,
    narrow_with: &[&str],
) -> Result<R, IpcError> {
    let mut all = std::mem::take(items(&mut result));
    let masked: Vec<usize> = all.iter_mut().map(Texts::mask).collect();
    let framing = result.mask();
    *items(&mut result) = all;
    if size(&result) > CAP {
        let mut all = std::mem::take(items(&mut result));
        let mut framed = |returned: usize| {
            *truncated(&mut result) = Some(Truncated {
                returned: returned as u32,
                narrow_with: narrow_with.iter().map(|&name| name.to_owned()).collect(),
                cap: Some(CAP as u32),
            });
            size(&result)
        };
        let sizes: Vec<usize> = all.iter().map(size).collect();
        let kept = kept(&sizes, &mut framed).ok_or_else(|| too_large(narrow_with))?;
        framed(kept);
        all.truncate(kept);
        *items(&mut result) = all;
    }
    let kept = items(&mut result).len();
    noted.masked += framing + masked[..kept].iter().sum::<usize>();
    Ok(result)
}

/// `result` with the newest of its entries that keep it within the cap, the
/// oldest left out and its bounds saying `cap`; `mcp.too-large` where not
/// even none of them does.
pub(super) fn newest(noted: &mut Noted, mut result: LogsResult) -> Result<LogsResult, IpcError> {
    let mut all = std::mem::take(&mut result.entries);
    let masked: Vec<usize> = all.iter_mut().map(Texts::mask).collect();
    let framing = result.mask();
    result.entries = all;
    if size(&result) > CAP {
        let mut all = std::mem::take(&mut result.entries);
        result.truncated.push(LogBound::Cap);
        let frame = size(&result);
        let sizes: Vec<usize> = all.iter().rev().map(size).collect();
        let kept = kept(&sizes, |_| frame).ok_or_else(|| too_large(NARROW_LOGS))?;
        result.entries = all.split_off(all.len() - kept);
    }
    let kept = result.entries.len();
    noted.masked += framing + masked[masked.len() - kept..].iter().sum::<usize>();
    Ok(result)
}

/// How many of the items of `sizes`, from the first, a result holds within
/// the cap that is `frame(kept)` characters without them; none where not
/// even none of them fits.
fn kept(sizes: &[usize], mut frame: impl FnMut(usize) -> usize) -> Option<usize> {
    let mut joined = Vec::with_capacity(sizes.len() + 1);
    joined.push(0);
    for size in sizes {
        joined.push(joined[joined.len() - 1] + size + 1);
    }
    let counts: Vec<usize> = (0..sizes.len()).collect();
    let fitting =
        counts.partition_point(|&kept| frame(kept) + joined[kept].saturating_sub(1) <= CAP);
    fitting.checked_sub(1)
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

/// Its characters as JSON.
fn size(value: &impl Serialize) -> usize {
    serde_json::to_string(value)
        .expect("a result serializes as JSON")
        .chars()
        .count()
}
