//! Edits a JSON file with comments, leaving the rest of it as it is.

/// Anything but spaces and comments.
struct Token {
    at: usize,
    what: What,
}

#[derive(PartialEq)]
enum What {
    /// A string, or a bare word: a key, maybe.
    Text(String),
    Mark(char),
}

/// `text` with `item` added at the end of the array `key` of its root object;
/// None if there is no such array, or it is empty.
pub fn push(text: &str, key: &str, item: &str) -> Option<String> {
    let tokens = tokens(text);
    let mut depth = 0_usize;
    let mut found = None;
    for (i, token) in tokens.iter().enumerate() {
        match token.what {
            What::Mark('{' | '[') => {
                depth += 1;
                let of_key = i >= 2
                    && tokens[i - 1].what == What::Mark(':')
                    && tokens[i - 2].what == What::Text(key.into());
                if depth == 2 && token.what == What::Mark('[') && of_key {
                    found = Some(i);
                }
            }
            What::Mark('}' | ']') => {
                depth = depth.checked_sub(1)?;
                if depth == 1
                    && let Some(open) = found
                {
                    // The last item's end, or the comma after it.
                    let last = &tokens[i - 1];
                    return (i - 1 > open).then(|| insert(text, last, item))?;
                }
            }
            _ => {}
        }
    }
    None
}

/// Adds `item` on the line after `last`, the end of an item or its comma.
fn insert(text: &str, last: &Token, item: &str) -> Option<String> {
    let What::Mark(mark) = last.what else {
        return None;
    };
    let (before, after) = text.split_at(last.at + mark.len_utf8());
    let (comma, own_comma) = if mark == ',' { ("", ",") } else { (",", "") };
    // A comment on the same line is about the item before.
    let line = after.find('\n').unwrap_or(after.len());
    let comment = if after[..line].trim_start().starts_with("//") {
        line
    } else {
        0
    };
    let (comment, after) = after.split_at(comment);
    let end = if after.starts_with(['\n', '\r']) {
        ""
    } else {
        "\n"
    };
    Some(format!(
        "{before}{comma}{comment}\n{item}{own_comma}{end}{after}"
    ))
}

fn tokens(text: &str) -> Vec<Token> {
    let bare = |c: char| c.is_alphanumeric() || "_$+-.".contains(c);
    let mut tokens = vec![];
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let (length, what) = if rest.starts_with("//") {
            (rest.find('\n').unwrap_or(rest.len()), None)
        } else if let Some(inside) = rest.strip_prefix("/*") {
            (inside.find("*/").map_or(rest.len(), |end| end + 4), None)
        } else if c == '"' || c == '\'' {
            let length = string_length(rest, c);
            let inside = rest[1..length].trim_end_matches(c);
            (length, Some(What::Text(inside.into())))
        } else if bare(c) {
            let length = rest.find(|c| !bare(c)).unwrap_or(rest.len());
            (length, Some(What::Text(rest[..length].into())))
        } else {
            let mark = (!c.is_whitespace()).then_some(What::Mark(c));
            (c.len_utf8(), mark)
        };
        tokens.extend(what.map(|what| Token { at, what }));
        at += length;
    }
    tokens
}

/// The length of the string `text` starts with, its quotes included.
fn string_length(text: &str, quote: char) -> usize {
    let mut escaped = false;
    for (i, c) in text.char_indices().skip(1) {
        match c {
            _ if escaped => escaped = false,
            '\\' => escaped = true,
            _ if c == quote => return i + c.len_utf8(),
            _ => {}
        }
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn push_x(text: &str) -> Option<String> {
        push(text, "a", "  {x: 1}")
    }

    #[test]
    fn an_item_goes_last() {
        assert_eq!(
            push_x("{\n\"a\": [\n  {y: 1}\n]}").unwrap(),
            "{\n\"a\": [\n  {y: 1},\n  {x: 1}\n]}"
        );
        assert_eq!(
            push_x("{a: [{y: 1}]}").unwrap(),
            "{a: [{y: 1},\n  {x: 1}\n]}"
        );
    }

    #[test]
    fn comments_stay_where_they_are() {
        assert_eq!(
            push_x("{a: [\n  {y: 1}, // why ]\n  /* {z: 1} ] */\n]}").unwrap(),
            "{a: [\n  {y: 1}, // why ]\n  {x: 1},\n  /* {z: 1} ] */\n]}"
        );
        assert_eq!(
            push_x("{a: [{y: 1} /*/ ] */]}").unwrap(),
            "{a: [{y: 1},\n  {x: 1}\n /*/ ] */]}"
        );
        assert_eq!(
            push_x("{a: [\n  {y: 1} // why\n]}").unwrap(),
            "{a: [\n  {y: 1}, // why\n  {x: 1}\n]}"
        );
    }

    #[test]
    fn only_the_roots_array_is_taken() {
        let text = r#"{"b": {"a": [{}]}, "c": "\"a\": [", /* "a": [{}] */ "a": [{"d": [1]}]}"#;
        assert_eq!(
            push_x(text).unwrap(),
            text.replace("[1]}]}", "[1]},\n  {x: 1}\n]}")
        );
        for none in ["{}", "{a: []}", "{b: [{}]}", "{a: {}}", "]", "{a: [{}"] {
            assert_eq!(push_x(none), None, "{none}");
        }
    }

    #[test]
    fn the_default_config_takes_another_command() {
        let text = include_str!("config.jsonc");
        let item = r#"    { "trigger": ["go x"], "actions": [{ "keys": "a" }] }"#;
        let new = push(text, "commands", item).unwrap();
        assert!(new.contains(item));
        let count = |text: &str| {
            let config: serde_json::Value = json5::from_str(text).unwrap();
            config["commands"].as_array().unwrap().len()
        };
        assert_eq!(count(&new), count(text) + 1);
    }
}
