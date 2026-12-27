//! What is taken out of the results of tools before they are sent to a provider: e-mail
//! addresses, telephone numbers and the folders of files. Names of people cannot be told from
//! other names, so they are not.

use serde_json::Value;

const MAIL: &str = "(e-mail)";
const PHONE: &str = "(telephone)";
const FOLDER: &str = "(folder)/";

/// `text`, the result of a tool, to send to a provider.
pub(super) fn redacted(text: &str) -> String {
    match serde_json::from_str::<Value>(text) {
        Ok(mut value) => {
            walk(&mut value);
            value.to_string()
        }
        Err(_) => plain(text),
    }
}

/// The depth is bounded by the parser.
fn walk(value: &mut Value) {
    match value {
        Value::String(text) => *text = plain(text),
        Value::Array(items) => items.iter_mut().for_each(walk),
        Value::Object(fields) => fields.values_mut().for_each(walk),
        _ => {}
    }
}

fn plain(text: &str) -> String {
    if let Some(name) = file_name(text) {
        return format!("{FOLDER}{name}");
    }
    let ends = |c: char| c.is_whitespace() || "<>()[]{},;:\"'\\".contains(c);
    let without_mail: String = text
        .split_inclusive(ends)
        .map(|word| {
            let bare = word.trim_end_matches(ends);
            if is_mail(bare) {
                format!("{MAIL}{}", &word[bare.len()..])
            } else {
                word.to_owned()
            }
        })
        .collect();
    without_phones(&without_mail)
}

/// The name of the file when `text` is an absolute path.
fn file_name(text: &str) -> Option<&str> {
    let bytes = text.as_bytes();
    let drive = matches!(bytes, [letter, b':', b'\\' | b'/', ..] if letter.is_ascii_alphabetic());
    let root = text.starts_with('/') && text[1..].contains('/');
    if text.contains('\n') || !(drive || root || text.starts_with("\\\\")) {
        return None;
    }
    text.rsplit(['/', '\\']).next()
}

fn is_mail(word: &str) -> bool {
    word.split_once('@').is_some_and(|(name, host)| {
        !name.is_empty() && host.split('.').count() > 1 && host.split('.').all(|p| !p.is_empty())
    })
}

/// Replaces numbers of 10 to 15 digits after a plus sign, and of 11 digits in groups after a zero.
fn without_phones(text: &str) -> String {
    let part = |c: char| c.is_ascii_digit() || " ()-".contains(c);
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find(['+', '0']) {
        let after = &rest[at + 1..];
        let length = after.find(|c| !part(c)).unwrap_or(after.len());
        let end = at + 1 + length;
        let run = rest[at..end].trim_end_matches([' ', '(', '-']);
        let digits = run.bytes().filter(u8::is_ascii_digit).count();
        let grouped = run.len() > digits;
        let alone = !out.ends_with(char::is_alphanumeric)
            && !rest[..at].ends_with(|c: char| c.is_alphanumeric() || ".,-".contains(c))
            && !rest[end..]
                .trim_start_matches(['.', ','])
                .starts_with(char::is_alphanumeric);
        let phone = if run.starts_with('+') {
            (10..=15).contains(&digits)
        } else {
            digits == 11 && grouped
        };
        out.push_str(&rest[..at]);
        if alone && phone {
            out.push_str(PHONE);
            rest = &rest[at + run.len()..];
        } else {
            // The whole run is skipped, or its tail would be looked at as a number of its own.
            out.push_str(&rest[at..end]);
            rest = &rest[end..];
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn contact_data_and_folders_are_taken_out_and_the_rest_stays() {
        for (text, sent) in [
            ("Ask <ada@example.com>, now", "Ask <(e-mail)>, now"),
            ("Tel: +90 532 123 45 67.", "Tel: (telephone)."),
            ("Tel: +90 532 123 45 67 / 2", "Tel: (telephone) / 2"),
            ("Tel: 0532 123 45 67", "Tel: (telephone)"),
            ("C:\\Users\\Ada\\plan 1.dxf", "(folder)/plan 1.dxf"),
            ("/home/ada/plan.dxf", "(folder)/plan.dxf"),
            ("\\\\server\\ada\\plan.dxf", "(folder)/plan.dxf"),
            // Neither identifiers nor measurements are contact data.
            ("01939457-123-7abc", "01939457-123-7abc"),
            ("0.12345678901 10000000000", "0.12345678901 10000000000"),
            ("1:100 / A@B 45@30", "1:100 / A@B 45@30"),
            ("Kapı Ø90 + 2100", "Kapı Ø90 + 2100"),
        ] {
            assert_eq!(plain(text), sent);
        }
        let result = json!({"objects": [{"text": "a@b.co", "x": 1.5}]}).to_string();
        let sent = json!({"objects": [{"text": MAIL, "x": 1.5}]}).to_string();
        assert_eq!(redacted(&result), sent);
    }
}
