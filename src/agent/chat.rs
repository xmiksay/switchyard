//! The common chat model (roadmap Fáze 8, `docs/agents.md` "Zobrazení"): what the UI shows of an
//! agent run, whatever its runtime. A runner maps its CLI's events to [`ChatItem`]s (stream
//! `chat`); the server writes the human and script messages (stream `input`). Pure serde — the
//! server, the runner and the SPA's TypeScript types share it.
//!
//! Every item serializes to at most [`MAX_ITEM_BYTES`]: a stored line is whole JSON, never cut.
//! Assistant text is split into parts of the same `id` (never dropped), tool inputs and outputs
//! are previews.

use serde::{Deserialize, Serialize};

/// The longest serialized item (below `exec::MAX_LINE_BYTES`, with room for masking).
pub const MAX_ITEM_BYTES: usize = 3584;
/// The longest JSON-escaped text of one part.
pub const MAX_PART_BYTES: usize = 3072;
/// The longest preview of a tool's input or output.
pub const MAX_PREVIEW_BYTES: usize = 1024;

/// Who wrote a message into a session.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChatAuthor {
    /// `user` or `script`.
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user_id: Option<String>,
    /// The script's slug (`agent_send`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum ChatItem {
    /// A message into the session (written by the server).
    User {
        message_id: String,
        seq: u32,
        author: ChatAuthor,
        part: u32,
        text: String,
    },
    /// Assistant text, in parts of one `id`.
    Text {
        id: String,
        part: u32,
        text: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
    },
    ToolUse {
        id: String,
        name: String,
        input_preview: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
    },
    ToolResult {
        tool_use_id: String,
        is_error: bool,
        output_preview: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        parent_tool_use_id: Option<String>,
    },
    /// A turn ended (the CLI's `result`).
    Turn {
        turn: u32,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        subtype: Option<String>,
        is_error: bool,
        /// What this turn cost.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cost_usd: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration_ms: Option<u64>,
    },
    /// The process started (`system/init`).
    System {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cli_version: Option<String>,
        #[serde(default, skip_serializing_if = "Vec::is_empty")]
        mcp_failed: Vec<String>,
    },
}

impl ChatItem {
    /// The item as one stored line (whole JSON, at most [`MAX_ITEM_BYTES`] for every item this
    /// module builds).
    pub fn to_line(&self) -> String {
        serde_json::to_string(self).unwrap_or_default()
    }
}

/// `s` cut to at most `max` bytes on a character boundary, `…` marking a cut.
pub fn cut(s: &str, max: usize) -> String {
    cut_marked(s, max, "…")
}

/// `s` cut to at most `max` bytes, `mark` included, on a character boundary; `mark` ends a cut.
pub fn cut_marked(s: &str, max: usize, mark: &str) -> String {
    if s.len() <= max {
        return s.to_owned();
    }
    let mut end = max.saturating_sub(mark.len());
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}{mark}", &s[..end])
}

/// A preview: at most [`MAX_PREVIEW_BYTES`] of JSON-escaped text.
pub fn preview(s: &str) -> String {
    let mut out = String::new();
    let mut used = 0;
    for c in s.chars() {
        used += escaped_len(c);
        if used > MAX_PREVIEW_BYTES - '…'.len_utf8() {
            out.push('…');
            return out;
        }
        out.push(c);
    }
    out
}

fn escaped_len(c: char) -> usize {
    match c {
        '"' | '\\' | '\n' | '\r' | '\t' | '\u{08}' | '\u{0c}' => 2,
        c if (c as u32) < 0x20 => 6,
        c => c.len_utf8(),
    }
}

/// `text` in parts whose JSON-escaped length is at most [`MAX_PART_BYTES`]; nothing is lost.
pub fn split(text: &str) -> Vec<String> {
    let mut parts = Vec::new();
    let mut part = String::new();
    let mut used = 0;
    for c in text.chars() {
        let len = escaped_len(c);
        if used + len > MAX_PART_BYTES {
            parts.push(std::mem::take(&mut part));
            used = 0;
        }
        part.push(c);
        used += len;
    }
    if !part.is_empty() || parts.is_empty() {
        parts.push(part);
    }
    parts
}

/// A message as `user` items (one per part).
pub fn user_items(message_id: &str, seq: u32, author: &ChatAuthor, text: &str) -> Vec<ChatItem> {
    split(text)
        .into_iter()
        .enumerate()
        .map(|(i, part)| ChatItem::User {
            message_id: message_id.to_owned(),
            seq,
            author: author.clone(),
            part: i as u32,
            text: part,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_text_is_split_into_whole_json_parts() {
        let text = format!("{}{}", "\"\n".repeat(3000), "é".repeat(4000));
        let parts = split(&text);
        assert!(parts.len() > 2);
        assert_eq!(parts.concat(), text);
        for (i, p) in parts.iter().enumerate() {
            let item = ChatItem::Text {
                id: "t".repeat(64),
                part: i as u32,
                text: p.clone(),
                parent_tool_use_id: Some("toolu_".repeat(8)),
            };
            let line = item.to_line();
            assert!(line.len() <= MAX_ITEM_BYTES, "{}", line.len());
            assert_eq!(serde_json::from_str::<ChatItem>(&line).unwrap(), item);
        }
        assert_eq!(split(""), vec![String::new()]);
    }

    #[test]
    fn previews_and_cuts_stay_small() {
        let p = preview(&"\u{1}".repeat(5000));
        assert!(serde_json::to_string(&p).unwrap().len() <= MAX_PREVIEW_BYTES + 2);
        assert_eq!(preview("short"), "short");
        assert_eq!(cut("abcdef", 4), "a…");
        assert_eq!(cut("abc", 4), "abc");
        assert_eq!(cut_marked("ééé", 5, "+"), "éé+");
        assert_eq!(cut_marked("abcdef", 6, "--"), "abcdef");
        let author = ChatAuthor {
            kind: "user".into(),
            user_id: Some("u".into()),
            script: None,
        };
        let items = user_items("m", 1, &author, &"x".repeat(7000));
        assert_eq!(items.len(), 3);
    }
}
