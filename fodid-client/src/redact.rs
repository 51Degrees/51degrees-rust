/* *********************************************************************
 * This Original Work is copyright of 51 Degrees Mobile Experts Limited.
 * Copyright 2026 51 Degrees Mobile Experts Limited, Davidson House,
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

//! Masking credentials in text that is about to be shown to a person.
//!
//! A 51Did call carries a resource key or a licence key, and the redeem call
//! can carry both. The 51Did routes take the resource key as part of the
//! route, so it sits in the address, and the service repeats a key back
//! inside its own reply when it cannot read it. Both of those are exactly
//! what an error message likes to quote. An error is printed by tests, by
//! logs and by whatever a consumer does with it, so anything that reaches an
//! error has to have the credentials masked first. A masked credential shows
//! its last 4 characters, with every character before them replaced, so a
//! reader can tell two keys apart but cannot use either, as the logging page
//! of the specification asks.
//!
//! [`redact_with`] is for code that knows the credentials it is holding, which
//! is the stronger form because it matches the exact value whatever the value
//! looks like. [`DidClient`](crate::DidClient) uses it, since it holds the
//! resource key and the licence key. [`redact`] is the backstop for code that
//! does not know them, and it works on shape alone, which is why
//! [`Error`](crate::Error) calls it on every free-text field it prints.
//!
//! The same rules are carried by the `redact` module of the
//! `fiftyone-pipeline-core` crate. The two are written out twice rather than
//! shared, because this crate is published on its own with a deliberately
//! small set of dependencies and takes none from the pipeline. Change the two
//! together.

use std::borrow::Cow;

/// A marker for a credential taken out whole. Nothing in this crate writes it.
#[deprecated(note = "credentials are masked to their last 4 characters, as `mask` does")]
pub const REDACTED: &str = "[redacted]";

/// The character written in place of each hidden character of a key.
const MASK: char = '*';

/// How many characters at the end of a key a message shows.
const VISIBLE_CHARACTERS: usize = 4;

/// Query-string parameter names whose value is a credential. Matched without
/// regard to case.
const CREDENTIAL_PARAMETERS: [&str; 6] = [
    "resource",
    "license",
    "licence",
    "resourcekey",
    "licensekey",
    "licensekeys",
];

/// What separates two keys in one parameter value, as the data update URL
/// lists its licence keys.
const KEY_SEPARATOR: u8 = b'|';

/// [`KEY_SEPARATOR`] percent-encoded, in lower case, as it is matched against
/// lower-cased text.
const ENCODED_KEY_SEPARATOR: &[u8] = b"%7c";

/// Path segments after which the next segment of a URL is a credential. The
/// 51Did routes take the resource key as part of the route rather than as a
/// query parameter, so the segment after `key` or `verify` is the key itself.
const CREDENTIAL_ROUTE_MARKERS: [&str; 4] = ["key", "verify", "resource", "resourcekey"];

/// The prefix a 51Degrees resource key starts with, used by the shape-based
/// backstop.
const KEY_PREFIX: &str = "AQ";

/// How many key characters must follow [`KEY_PREFIX`] before a run is treated
/// as a key. Long enough that ordinary words do not match.
const KEY_MINIMUM_TAIL: usize = 12;

/// `key` as a message may show it, being its last 4 characters with one `*`
/// for each character before them. A key of 4 characters or fewer is all `*`.
pub fn mask(key: &str) -> String {
    let length = key.chars().count();
    let hidden = if length > VISIBLE_CHARACTERS {
        length - VISIBLE_CHARACTERS
    } else {
        length
    };
    let mut out = String::with_capacity(key.len());
    out.extend(std::iter::repeat_n(MASK, hidden));
    out.extend(key.chars().skip(hidden));
    out
}

/// Mask anything that has the shape of a credential in `text`.
///
/// This knows no actual values, so it works on shape alone, being the value of
/// a `resource`, `license`, `licence`, `licenseKey` or `licenseKeys` query
/// parameter, each key of such a value separated by `|` on its own, the URL
/// path segment that follows a `key`, `verify` or `resource` segment, and any
/// run that starts `AQ` and carries at least twelve more key characters. Each
/// is written as [`mask`] writes it.
///
/// Use [`redact_with`] wherever the caller holds the values, because matching
/// the value itself also catches a key this one would not recognise.
///
/// The text comes back borrowed when there was nothing to mask.
pub fn redact(text: &str) -> Cow<'_, str> {
    redact_with(text, &[] as &[&str])
}

/// Mask `secrets`, and anything that has the shape of a credential, in
/// `text`, each as [`mask`] writes it.
///
/// Each secret is masked both as it is and in its percent-encoded form, since
/// a value in a URL has usually been encoded by the time it reaches an error.
/// The longest secret is masked first, so one that holds another is masked
/// whole. A secret that is only whitespace is ignored. The shape-based rules
/// of [`redact`] run afterwards, so a credential the caller did not know about
/// is still masked.
///
/// The text comes back borrowed when there was nothing to mask.
pub fn redact_with<'a, S: AsRef<str>>(text: &'a str, secrets: &[S]) -> Cow<'a, str> {
    let mut current: Cow<'a, str> = Cow::Borrowed(text);

    let mut known: Vec<&str> = secrets
        .iter()
        .map(|secret| secret.as_ref().trim())
        .filter(|secret| !secret.is_empty())
        .collect();
    known.sort_by_key(|secret| std::cmp::Reverse(secret.len()));
    for secret in known {
        if let Some(replaced) = mask_all(&current, secret) {
            current = Cow::Owned(replaced);
        }
        let encoded = percent_encode(secret);
        if encoded != secret {
            if let Some(replaced) = mask_all(&current, &encoded) {
                current = Cow::Owned(replaced);
            }
        }
    }

    if let Some(replaced) = redact_by_shape(&current) {
        current = Cow::Owned(replaced);
    }
    current
}

/// What takes the place of a value [`hide_with`] leaves out whole.
pub const HIDDEN: &str = "(hidden)";

/// The values to hide for a License Key setting, being the setting whole and,
/// where it joins several keys with `,` or `|`, each of them, because an
/// answer can repeat just one.
pub(crate) fn license_keys(setting: &str) -> Vec<String> {
    let mut keys = vec![setting.to_owned()];
    keys.extend(
        setting
            .split([',', '|'])
            .map(str::trim)
            .filter(|key| !key.is_empty() && *key != setting)
            .map(str::to_owned),
    );
    keys
}

/// Leave `secrets` out of `text` whole, writing [`HIDDEN`] in place of each,
/// and then mask anything else that has the shape of a credential, as
/// [`redact`] does.
///
/// This is for a value no part of which may reach a message, being a License
/// Key, a sealed Human Confidence result or its transaction, as
/// [What a package never exposes](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#what-a-package-never-exposes)
/// asks: "in whole or in part". Each secret is found as [`leave_out`] finds it.
///
/// The text comes back borrowed when there was nothing to hide or mask.
pub fn hide_with<'a, S: AsRef<str>>(text: &'a str, secrets: &[S]) -> Cow<'a, str> {
    let mut current = leave_out(text, secrets);
    if let Some(replaced) = redact_by_shape(&current) {
        current = Cow::Owned(replaced);
    }
    current
}

/// Leave `secrets` out of `text` whole, writing [`HIDDEN`] in place of each,
/// and leave everything else as it is.
///
/// Each secret is found as it is and in its percent-encoded form, in any
/// letter case. Every one is looked for in the text as it came, and matches
/// that overlap or touch are left out as one, so leaving one out can't leave
/// part of another behind. A secret that is only whitespace is ignored.
///
/// The text comes back borrowed when it holds none of them.
pub fn leave_out<'a, S: AsRef<str>>(text: &'a str, secrets: &[S]) -> Cow<'a, str> {
    // Changing the case of ASCII alone keeps every byte in its place, so a
    // position in one text is the same position in the other.
    let lower = text.to_ascii_lowercase();
    let mut matches: Vec<(usize, usize)> = Vec::new();
    for secret in secrets {
        let secret = secret.as_ref().trim().to_ascii_lowercase();
        if !secret.is_empty() {
            collect_matches(&lower, &secret, &mut matches);
            let encoded = percent_encode(&secret).to_ascii_lowercase();
            if encoded != secret {
                collect_matches(&lower, &encoded, &mut matches);
            }
        }
    }
    if matches.is_empty() {
        return Cow::Borrowed(text);
    }
    matches.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut covered: Option<usize> = None;
    for (start, end) in matches {
        if covered.is_none_or(|covered| start > covered) {
            out.push_str(&text[covered.unwrap_or(0)..start]);
            out.push_str(HIDDEN);
        }
        covered = covered.max(Some(end));
    }
    out.push_str(&text[covered.unwrap_or(0)..]);
    Cow::Owned(out)
}

/// Add the range of every match of `value` in `text`, the ones that overlap
/// included. A sealed result comes from the browser and can be any length, so
/// the text is read once and never gone back over after a part match, and no
/// value can make this slow (the Knuth-Morris-Pratt search).
fn collect_matches(text: &str, value: &str, matches: &mut Vec<(usize, usize)>) {
    let (text, value) = (text.as_bytes(), value.as_bytes());
    if value.len() > text.len() {
        return;
    }
    // For each part match, the longest shorter one that ends at the same
    // place.
    let mut shorter = vec![0usize; value.len()];
    let next = |shorter: &[usize], mut matched: usize, byte: u8| {
        while matched > 0 && value[matched] != byte {
            matched = shorter[matched - 1];
        }
        matched + usize::from(value[matched] == byte)
    };
    let mut matched = 0;
    for index in 1..value.len() {
        matched = next(&shorter, matched, value[index]);
        shorter[index] = matched;
    }
    matched = 0;
    for (index, &byte) in text.iter().enumerate() {
        matched = next(&shorter, matched, byte);
        if matched == value.len() {
            matches.push((index + 1 - matched, index + 1));
            matched = shorter[matched - 1];
        }
    }
}

/// Mask every occurrence of `needle`, or return `None` when the needle is not
/// there, so the caller can keep a borrowed value.
fn mask_all(haystack: &str, needle: &str) -> Option<String> {
    if haystack.contains(needle) {
        Some(haystack.replace(needle, &mask(needle)))
    } else {
        None
    }
}

/// Percent-encode `value` the way a URL path segment or query value is
/// encoded, leaving only the unreserved characters of RFC 3986 as they are.
fn percent_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

/// Apply the three shape-based rules in one pass, or return `None` when none of
/// them changed anything.
///
/// The ranges every rule wants masked are collected first and the text is
/// rebuilt once. Ranges that overlap are masked as one, so two rules that
/// cover the same run (a key-shaped value in a `resource` parameter, for
/// example) show its last 4 characters once.
fn redact_by_shape(text: &str) -> Option<String> {
    let mut ranges: Vec<(usize, usize)> = Vec::new();
    collect_parameter_values(text, &mut ranges);
    collect_route_segments(text, &mut ranges);
    collect_key_shaped_runs(text, &mut ranges);
    if ranges.is_empty() {
        return None;
    }

    ranges.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::with_capacity(ranges.len());
    for (start, end) in ranges {
        if let Some(last) = merged.last_mut() {
            if start < last.1 {
                last.1 = last.1.max(end);
                continue;
            }
        }
        merged.push((start, end));
    }

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0usize;
    for (start, end) in merged {
        out.push_str(&text[cursor..start]);
        out.push_str(&mask(&text[start..end]));
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    (out != text).then_some(out)
}

/// Find each key in the value of every credential-carrying query parameter.
fn collect_parameter_values(text: &str, ranges: &mut Vec<(usize, usize)>) {
    let lowered = text.to_ascii_lowercase();
    for name in CREDENTIAL_PARAMETERS {
        // A name inside a value already covered adds nothing to it.
        let mut covered = 0;
        for (index, _) in lowered.match_indices(name) {
            if index < covered || !is_parameter_start(&lowered, index) {
                continue;
            }
            let after_name = index + name.len();
            if lowered.as_bytes().get(after_name) != Some(&b'=') {
                continue;
            }
            let start = after_name + 1;
            let end = start + value_length(&text[start..], is_parameter_value_end);
            collect_keys(lowered.as_bytes(), start, end, ranges);
            covered = end;
        }
    }
}

/// Add the range of each key in the parameter value from `start` to `end`,
/// splitting it where [`KEY_SEPARATOR`] or its encoded form falls.
fn collect_keys(lowered: &[u8], start: usize, end: usize, ranges: &mut Vec<(usize, usize)>) {
    let mut key_start = start;
    let mut index = start;
    while index < end {
        let separator = if lowered[index] == KEY_SEPARATOR {
            1
        } else if lowered[index..end].starts_with(ENCODED_KEY_SEPARATOR) {
            ENCODED_KEY_SEPARATOR.len()
        } else {
            0
        };
        if separator == 0 {
            index += 1;
            continue;
        }
        if index > key_start {
            ranges.push((key_start, index));
        }
        index += separator;
        key_start = index;
    }
    if end > key_start {
        ranges.push((key_start, end));
    }
}

/// True when the parameter name at `index` starts a parameter rather than
/// ending a longer word, so `resource=` matches where `myresource=` does not.
fn is_parameter_start(text: &str, index: usize) -> bool {
    if index == 0 {
        return true;
    }
    match text.as_bytes()[index - 1] {
        b'?' | b'&' | b';' => true,
        byte => !(byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'%')),
    }
}

/// True for a character that ends a query parameter value, being the start of
/// the next parameter, the fragment, or the end of a URL quoted inside prose.
fn is_parameter_value_end(byte: u8) -> bool {
    matches!(
        byte,
        b'&' | b'#' | b'\'' | b'"' | b'<' | b'>' | b')' | b',' | b'\\'
    ) || byte.is_ascii_whitespace()
}

/// Find the path segment after any marker segment of a URL, which is where the
/// 51Did routes carry the resource key.
///
/// Only text that looks like a URL is examined, so prose that happens to carry
/// the word `key` is left alone.
fn collect_route_segments(text: &str, ranges: &mut Vec<(usize, usize)>) {
    // A URL inside the path of one already read has no segment left to find.
    let mut covered = 0;
    for (scheme_index, _) in text.match_indices("://") {
        if scheme_index < covered {
            continue;
        }
        let mut cursor = scheme_index + "://".len();
        // Step over the authority, which is everything up to the first slash.
        cursor += value_length(&text[cursor..], |byte| byte == b'/' || is_url_end(byte));
        let mut previous: Option<&str> = None;
        while text.as_bytes().get(cursor) == Some(&b'/') {
            cursor += 1;
            let length = value_length(&text[cursor..], |byte| {
                matches!(byte, b'/' | b'?' | b'#') || is_url_end(byte)
            });
            let segment = &text[cursor..cursor + length];
            let follows_marker = previous.is_some_and(|name| {
                CREDENTIAL_ROUTE_MARKERS
                    .iter()
                    .any(|marker| name.eq_ignore_ascii_case(marker))
            });
            if length > 0 && follows_marker {
                ranges.push((cursor, cursor + length));
            }
            previous = Some(segment);
            cursor += length;
        }
        covered = cursor;
    }
}

/// True for a character that cannot be part of a URL in running text, so a URL
/// quoted inside a sentence stops where the sentence takes over.
fn is_url_end(byte: u8) -> bool {
    matches!(byte, b'\'' | b'"' | b'<' | b'>' | b')' | b',' | b'\\') || byte.is_ascii_whitespace()
}

/// Find every run that has the shape of a resource key, wherever it sits. This
/// is what catches the service quoting the key back inside its own message.
fn collect_key_shaped_runs(text: &str, ranges: &mut Vec<(usize, usize)>) {
    let bytes = text.as_bytes();
    for (index, _) in text.match_indices(KEY_PREFIX) {
        if index > 0 && is_key_byte(bytes[index - 1]) {
            continue;
        }
        let mut end = index + KEY_PREFIX.len();
        while end < bytes.len() && is_key_byte(bytes[end]) {
            end += 1;
        }
        if end - index - KEY_PREFIX.len() >= KEY_MINIMUM_TAIL {
            ranges.push((index, end));
        }
    }
}

/// True for a character a base64url resource key is made of.
fn is_key_byte(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_')
}

/// The number of bytes before the first byte `is_end` accepts, or the whole
/// length when it accepts none.
fn value_length(text: &str, is_end: impl Fn(u8) -> bool) -> usize {
    text.bytes().position(is_end).unwrap_or(text.len())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The only key-shaped value written anywhere in this repository. It is not
    /// a real resource key and the service refuses it.
    const NOT_A_KEY: &str = "AQ-NOT-A-REAL-KEY-000000";

    /// [`NOT_A_KEY`] as a message shows it, with its last 4 characters.
    const NOT_A_KEY_MASKED: &str = "********************0000";

    #[test]
    fn text_with_nothing_to_remove_is_borrowed() {
        let out = redact("cloud request failed with status 503");
        assert!(matches!(out, Cow::Borrowed(_)));
        assert_eq!(out, "cloud request failed with status 503");
    }

    #[test]
    fn a_resource_parameter_value_shows_only_its_last_four_characters() {
        let out = redact(
            "https://cloud.51degrees.com/api/v4/accessibleproperties?resource=secretvalue1234",
        );
        assert_eq!(
            out,
            "https://cloud.51degrees.com/api/v4/accessibleproperties?resource=***********1234"
        );
    }

    #[test]
    fn a_licence_parameter_value_is_masked_whatever_the_spelling() {
        for name in ["license", "licence", "License"] {
            let text =
                format!("https://cloud/json?resource=abcdefghijkl&{name}=licencevalue1234&x=1");
            let out = redact(&text);
            assert!(
                !out.contains("licencevalue1234"),
                "{name} was left in {out}"
            );
            assert!(
                out.contains(&format!("{name}=************1234&x=1")),
                "the masked key or the rest of the query was lost: {out}"
            );
        }
    }

    #[test]
    fn each_key_in_a_licence_keys_parameter_shows_its_own_last_four_characters() {
        for name in ["LicenseKeys", "LicenseKey", "licensekeys"] {
            let text = format!(
                "https://distributor.example.test/api/v2/download?{name}=\
                 ABCDEFGHIJKL|MNOPQRSTUVWX&Download=True&Type=HashV41"
            );
            let out = redact(&text);
            assert_eq!(
                out,
                format!(
                    "https://distributor.example.test/api/v2/download?{name}=\
                     ********IJKL|********UVWX&Download=True&Type=HashV41"
                )
            );
        }
    }

    #[test]
    fn keys_separated_by_an_encoded_bar_are_masked_one_by_one() {
        let out = redact("https://d.example.test/f?LicenseKeys=ABCDEFGHIJKL%7CMNOPQRSTUVWX");
        assert_eq!(
            out,
            "https://d.example.test/f?LicenseKeys=********IJKL%7C********UVWX"
        );
    }

    #[test]
    fn a_parameter_name_that_only_ends_in_resource_is_left_alone() {
        let out = redact("https://cloud/json?myresource=keepthisvalue&a=1");
        assert_eq!(out, "https://cloud/json?myresource=keepthisvalue&a=1");
    }

    #[test]
    fn a_key_in_a_route_shows_only_its_last_four_characters() {
        let out = redact(
            "failed to send request to 'https://cloud.51degrees.com/api/v4/id/key/somekeyvalue'",
        );
        assert_eq!(
            out,
            "failed to send request to 'https://cloud.51degrees.com/api/v4/id/key/********alue'"
        );
    }

    #[test]
    fn a_key_in_a_verify_route_is_masked_and_the_query_survives() {
        let out = redact("https://cloud/api/v4/id/verify/somekeyvalue?51did=abc&owid=abc");
        assert_eq!(
            out,
            "https://cloud/api/v4/id/verify/********alue?51did=abc&owid=abc"
        );
    }

    #[test]
    fn prose_about_a_key_is_not_a_route() {
        let out = redact("the published signing key could not be used");
        assert_eq!(out, "the published signing key could not be used");
    }

    #[test]
    fn a_key_shaped_run_is_masked_wherever_it_sits() {
        let text = format!("'{NOT_A_KEY}' could not be read as a valid resource key.");
        let out = redact(&text);
        assert_eq!(
            out,
            format!("'{NOT_A_KEY_MASKED}' could not be read as a valid resource key.")
        );
    }

    #[test]
    fn a_word_beginning_aq_is_not_a_key() {
        let out = redact("the AQueduct failed");
        assert_eq!(out, "the AQueduct failed");
    }

    #[test]
    fn a_known_key_shows_only_its_last_four_characters() {
        let out = redact_with(
            "the service refused 'plain-old-credential'",
            &["plain-old-credential"],
        );
        assert_eq!(out, "the service refused '****************tial'");
    }

    #[test]
    fn a_known_key_is_masked_in_its_percent_encoded_form() {
        let out = redact_with("the service refused 'a%2Fb%2Bc-value'", &["a/b+c-value"]);
        assert_eq!(out, "the service refused '***********alue'");
    }

    #[test]
    fn a_known_key_of_four_characters_or_fewer_is_replaced_entirely() {
        let out = redact_with("the licence key 'KEY1' was refused", &["KEY1"]);
        assert_eq!(out, "the licence key '****' was refused");
    }

    #[test]
    fn hide_with_leaves_no_part_of_a_known_value() {
        let out = hide_with(
            "refused 'plain-old-credential' and 'a%2Fb%2Bc-value'",
            &["plain-old-credential", "a/b+c-value"],
        );
        assert_eq!(out, "refused '(hidden)' and '(hidden)'");
        assert!(!out.contains("tial") && !out.contains("alue"));
    }

    #[test]
    fn hide_with_finds_a_value_in_any_letter_case() {
        let out = hide_with(
            "É refused 'PLAIN-old-credential' and 'A%2fb%2Bc-Value', é",
            &["plain-old-credential", "a/b+c-value"],
        );
        assert_eq!(out, "É refused '(hidden)' and '(hidden)', é");
    }

    #[test]
    fn hide_with_hides_the_longer_of_two_overlapping_values_whole() {
        let out = hide_with("value: ABCDEFGH", &["CDEF", "ABCDEFGH"]);
        assert_eq!(out, "value: (hidden)");
    }
    /// A page can guess the words around the key in the cloud's answer, and
    /// send them with part of the key as its sealed result.
    #[test]
    fn hide_with_leaves_no_part_of_a_key_another_value_overlaps() {
        let key = "TESTKEYNOTREALABCDEFGH1234";
        let text = format!("The license key {key} for this account of yours, sorry");
        for (sealed, shown) in [
            (
                "4 for this account of yours, sorry",
                "The license key (hidden)",
            ),
            (
                "The license key T",
                "(hidden) for this account of yours, sorry",
            ),
            (
                "NOTREAL",
                "The license key (hidden) for this account of yours, sorry",
            ),
        ] {
            assert_eq!(hide_with(&text, &[sealed, key]), shown);
        }
        assert_eq!(hide_with("is abcabcabc.", &["abcabc"]), "is (hidden).");
        assert_eq!(
            hide_with("a KEYONEKEYTWO b", &["KEYONE", "KEYTWO"]),
            "a (hidden) b"
        );
    }

    /// A sealed result comes from the browser, so it can be anything. The
    /// limit leaves room for a busy machine and a debug build.
    #[test]
    fn a_sealed_result_of_a_million_characters_is_hidden_soon() {
        let half = 500_000;
        let almost = "a".repeat(2 * half);
        for sealed in [
            "Ab1.".repeat(half / 2),
            "+".repeat(2 * half),
            format!("{}b{}", "a".repeat(half), "a".repeat(half - 1)),
        ] {
            let text = format!("Refused secret+key123 and {sealed} {almost}");
            let started = std::time::Instant::now();
            let shown = hide_with(&text, &[sealed.as_str(), "SECRET+KEY123"]);
            assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
            // Compared first, so a failure does not print the whole text.
            let expected = format!("Refused (hidden) and (hidden) {almost}");
            assert!(shown == expected.as_str());
        }
    }

    /// Text can repeat what a browser sent, so masking by shape can't be made
    /// slow either.
    #[test]
    fn a_million_characters_are_masked_by_shape_soon() {
        for text in ["license=".repeat(125_000), "a://b/key/c".repeat(100_000)] {
            let started = std::time::Instant::now();
            assert!(redact(&text) != text.as_str());
            assert!(started.elapsed().as_secs() < 10, "{:?}", started.elapsed());
        }
    }

    #[test]
    fn a_blank_secret_is_ignored() {
        let out = redact_with("nothing to see", &["   ", ""]);
        assert_eq!(out, "nothing to see");
    }

    #[test]
    fn a_masked_key_is_left_as_it_is() {
        let text = "the licence '************MNOP' and ?resource=***********1234";
        let out = redact_with(text, &["ABCDEFGHIJKLMNOP"]);
        assert_eq!(out, text);
    }

    #[test]
    fn two_rules_covering_the_same_run_mask_it_once() {
        let text = format!("https://cloud/json?resource={NOT_A_KEY}");
        let out = redact(&text);
        assert_eq!(
            out,
            format!("https://cloud/json?resource={NOT_A_KEY_MASKED}")
        );
    }

    #[test]
    fn the_reason_survives_masking() {
        let text = format!(
            "Cloud service at 'https://cloud/json?resource={NOT_A_KEY}' returned status \
             code '400' with content {{\"errors\":[\"'{NOT_A_KEY}' could not be read as a \
             valid resource key.\"]}}"
        );
        let out = redact(&text);
        assert!(!out.contains(NOT_A_KEY), "the key survived: {out}");
        assert!(out.contains("status code '400'"));
        assert!(out.contains("could not be read as a valid resource key"));
    }

    #[test]
    fn multi_byte_text_is_not_split() {
        let text = format!("réponse refusée pour '{NOT_A_KEY}' à Paris");
        let out = redact(&text);
        assert_eq!(
            out,
            format!("réponse refusée pour '{NOT_A_KEY_MASKED}' à Paris")
        );
    }
}
