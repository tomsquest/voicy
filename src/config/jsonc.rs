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
    let open = root_value(&tokens, key)?;
    if tokens.get(open)?.what != What::Mark('[') {
        return None;
    }
    let mut depth = 0_usize;
    for (i, token) in tokens.iter().enumerate().skip(open) {
        match token.what {
            What::Mark('{' | '[') => depth += 1,
            What::Mark('}' | ']') => depth -= 1,
            _ => {}
        }
        if depth == 0 {
            // The last item's end, or the comma after it.
            return (i - 1 > open).then(|| insert(text, &tokens[i - 1], item))?;
        }
    }
    None
}

/// `text` with the bare value (a number, true…) of its root object's `key` set to
/// `value`, added first if there is no such key; None if it isn't a bare value.
pub fn set(text: &str, key: &str, value: &str) -> Option<String> {
    let tokens = tokens(text);
    let Some(old) = root_value(&tokens, key) else {
        let root = tokens
            .first()
            .filter(|token| token.what == What::Mark('{'))?;
        let (before, after) = text.split_at(root.at + 1);
        return Some(format!("{before}\n  \"{key}\": {value},{after}"));
    };
    let old = tokens.get(old)?;
    let What::Text(old_value) = &old.what else {
        return None;
    };
    if text[old.at..].starts_with(['"', '\'']) {
        return None;
    }
    let end = old.at + old_value.len();
    Some(format!("{}{value}{}", &text[..old.at], &text[end..]))
}

/// The index of the token which starts the value of the root object's `key`.
fn root_value(tokens: &[Token], key: &str) -> Option<usize> {
    let mut depth = 0_usize;
    for (i, pair) in tokens.windows(2).enumerate() {
        match &pair[0].what {
            What::Mark('{' | '[') => depth += 1,
            What::Mark('}' | ']') => depth = depth.checked_sub(1)?,
            What::Text(name) if depth == 1 && name == key && pair[1].what == What::Mark(':') => {
                return Some(i + 2);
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
    fn a_value_is_set_in_place() {
        let text = "{\n  // why\n  a: 0.6, // a\n  \"b\": {\"a\": 1, c: [{a: 2}]},\n  d: \"x\"\n}";
        assert_eq!(
            set(text, "a", "0.7").unwrap(),
            text.replace("a: 0.6", "a: 0.7")
        );
        for none in ["b", "d"] {
            assert_eq!(set(text, none, "1"), None, "{none}");
        }
    }

    #[test]
    fn a_value_missing_is_added() {
        let text = "// why\n{\n  b: [{a: 1}]\n}";
        assert_eq!(
            set(text, "a", "0.7").unwrap(),
            "// why\n{\n  \"a\": 0.7,\n  b: [{a: 1}]\n}"
        );
        assert_eq!(set("[]", "a", "1"), None);
    }

    #[test]
    fn the_default_config_takes_another_command() {
        let text = include_str!("default.jsonc");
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
