/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2027 51 Degrees Mobile Experts Limited, Davidson House,
 * Forbury Square, Reading, Berkshire, United Kingdom RG1 3EU.
 *
 * This Original Work is licensed under the European Union Public Licence
 * (EUPL) v.1.2 and is subject to its terms as set out below.
 *
 * If a copy of the EUPL was not distributed with this file, You can obtain
 * one at https://opensource.org/licenses/EUPL-1.2.
 *
 * The 'Compatible Licences' set out in the Appendix to the EUPL (as may be
 * amended by the European Commission) shall be deemed incompatible for
 * the purposes of the Work and the provisions of the compatibility
 * clause in Article 5 of the EUPL shall not apply.
 *
 * If using the Work as, or as part of, a network application, by
 * including the attribution notice(s) required under Article 5 of the EUPL
 * in the end user terms of the application under an appropriate heading,
 * such notice(s) shall fulfill the requirements of that article.
 * ********************************************************************* */

//! Leaving a License Key out of a JSON document, whichever of its characters
//! are escaped and wherever it is.
//!
//! The same code is in the `json` module of the `fodid-client`
//! crate. Change the two together.

use std::borrow::Cow;

use serde_json::Value;

use fiftyone_pipeline_core::redact::{leave_out, HIDDEN};

/// Leave `secrets` out of every string in `json`, member names included, and
/// write a number that is one of them as the string [`HIDDEN`].
///
/// Everything without a secret keeps every byte, and a document with none is
/// borrowed. Text that is not JSON is cleaned as [`leave_out`] cleans text.
pub(crate) fn leave_out_of_json<'a>(json: &'a str, secrets: &[String]) -> Cow<'a, str> {
    let as_text = leave_out(json, secrets);
    if matches!(as_text, Cow::Borrowed(_)) || serde_json::from_str::<Value>(json).is_err() {
        return as_text;
    }
    rewrite(json, |token, _| {
        if !token.starts_with('"') {
            return secrets
                .iter()
                .any(|secret| secret.trim().eq_ignore_ascii_case(token))
                .then(|| quoted(HIDDEN));
        }
        match leave_out(&serde_json::from_str::<String>(token).ok()?, secrets) {
            Cow::Owned(hidden) => Some(quoted(&hidden)),
            Cow::Borrowed(_) => None,
        }
    })
}

/// Leave `values` out of every string value in a member that `chosen` picks by
/// its name and the text its value starts with.
///
/// Everything else keeps every byte, and a document with nothing to leave out,
/// or that is not JSON, is borrowed.
pub(crate) fn leave_out_of_members<'a>(
    json: &'a str,
    values: &[String],
    chosen: impl Fn(&str, &str) -> bool,
) -> Cow<'a, str> {
    if matches!(leave_out(json, values), Cow::Borrowed(_))
        || serde_json::from_str::<Value>(json).is_err()
    {
        return Cow::Borrowed(json);
    }
    let (mut read, mut depth) = (0, 0usize);
    // How deep the member picked is, while in it.
    let mut picked: Option<usize> = None;
    rewrite(json, |token, after| {
        let end = json.len() - after.len();
        for byte in json[read..end - token.len()].bytes() {
            match byte {
                b'{' | b'[' => depth += 1,
                b'}' | b']' => {
                    depth -= 1;
                    picked = picked.filter(|&at| at <= depth);
                }
                _ => {}
            }
        }
        read = end;
        if !token.starts_with('"') {
            return None;
        }
        let text = serde_json::from_str::<String>(token).ok()?;
        if let Some(value) = after.trim_start().strip_prefix(':') {
            if !picked.is_some_and(|at| at < depth) {
                picked = chosen(&text, value.trim_start()).then_some(depth);
            }
            return None;
        }
        picked?;
        match leave_out(&text, values) {
            Cow::Owned(hidden) => Some(quoted(&hidden)),
            Cow::Borrowed(_) => None,
        }
    })
}

/// `json`, which must be valid, with each number that reading it would write
/// in another way as a string of its own digits.
pub(crate) fn with_own_digits(json: &str) -> Cow<'_, str> {
    rewrite(json, |token, _| {
        if token.starts_with('"') {
            return None;
        }
        let written = serde_json::from_str::<Value>(token).ok()?.to_string();
        (written != token).then(|| quoted(token))
    })
}

/// `text` as a JSON string.
fn quoted(text: &str) -> String {
    Value::from(text).to_string()
}

/// The valid document `json` with each string and number replaced by what
/// `replace` gives for it and the text after it, and everything else as it
/// came.
fn rewrite(json: &str, mut replace: impl FnMut(&str, &str) -> Option<String>) -> Cow<'_, str> {
    let bytes = json.as_bytes();
    let mut out = String::new();
    let mut copied = 0;
    let mut at = 0;
    while at < bytes.len() {
        let start = at;
        at += 1;
        match bytes[start] {
            b'"' => {
                while bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b'-' | b'0'..=b'9' => {
                while at < bytes.len()
                    && matches!(bytes[at], b'0'..=b'9' | b'.' | b'e' | b'E' | b'+' | b'-')
                {
                    at += 1;
                }
            }
            _ => continue,
        }
        if let Some(new) = replace(&json[start..at], &json[at..]) {
            out.push_str(&json[copied..start]);
            out.push_str(&new);
            copied = at;
        }
    }
    if copied == 0 {
        return Cow::Borrowed(json);
    }
    out.push_str(&json[copied..]);
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(keys: &[&str]) -> Vec<String> {
        keys.iter().map(|key| key.to_string()).collect()
    }

    #[test]
    fn the_key_is_left_out_of_names_values_and_numbers() {
        let json = r#"{ "a\u0062c": 1.50, "Is \u0053ECRET\u002bKEY":["x\/y", "secret%2Bkey"],
            "n":12345678901234567890123, "m":-123, "o":"\n123" }"#;
        let hidden = leave_out_of_json(
            json,
            &keys(&["SECRET+KEY", "12345678901234567890123", "n123"]),
        );
        assert_eq!(
            hidden,
            r#"{ "a\u0062c": 1.50, "Is (hidden)":["x\/y", "(hidden)"],
            "n":"(hidden)", "m":-123, "o":"\n123" }"#
        );
    }

    #[test]
    fn a_document_without_the_key_is_borrowed() {
        let json = r#"{ "a\u0062c" : 1.50, "b":["\/", 150, "SECRET"] }"#;
        let same = leave_out_of_json(json, &keys(&["SECRET+KEY", "50"]));
        assert_eq!(same, json);
    }

    #[test]
    fn text_that_is_not_json_is_cleaned_as_text() {
        let hidden = leave_out_of_json(r#"<p>\u0053ECRET\/KEY"#, &keys(&["SECRET/KEY"]));
        assert_eq!(hidden, "<p>(hidden)");
    }

    /// Text that starts as JSON and isn't, with a key that has a quote mark.
    #[test]
    fn text_that_is_cut_short_is_cleaned_as_text() {
        for text in [r#"{"a":"SE"CRET"#, r#"["SE\"CRET"#, r#"["b\","SE"CRET\"#] {
            let hidden = leave_out_of_json(text, &keys(&["SE\"CRET"]));
            assert_eq!(
                hidden,
                text.replace(r#"SE\"CRET"#, "SE\"CRET")
                    .replace("SE\"CRET", "(hidden)")
            );
        }
        assert_eq!(
            leave_out_of_json(r#"["SE\"CRET", 1]"#, &keys(&["SE\"CRET"])),
            r#"["(hidden)", 1]"#
        );
    }

    #[test]
    fn a_number_keeps_its_own_digits() {
        let json = r#"{"errors":[12345678901234567890123,1.50,12,"3.0"]}"#;
        assert_eq!(
            with_own_digits(json),
            r#"{"errors":["12345678901234567890123","1.50",12,"3.0"]}"#
        );
    }

    #[test]
    fn only_the_key_in_a_list_is_replaced() {
        for item in [r#""\u0061""#, r#""%61""#, "1", r#""a""#] {
            let count = 2_000 / item.len();
            let json = format!(r#"["SECRET+KEY",{}1]"#, format!("{item},").repeat(count));
            let hidden = leave_out_of_json(&json, &keys(&["SECRET+KEY", &"a".repeat(200)]));
            assert!(hidden == json.replace("SECRET+KEY", "(hidden)"));
        }
    }
}
