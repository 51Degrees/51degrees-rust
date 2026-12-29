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

/// How many [`MASK`] characters in a row [`hide_apart`] reads as a masked key.
const MASKED_RUN: usize = 12;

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

/// The ones of [`CREDENTIAL_PARAMETERS`] whose value is a License Key.
const LICENSE_KEY_PARAMETERS: [&str; 4] = ["license", "licence", "licensekey", "licensekeys"];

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

/// The values to hide for a License Key setting, being the setting whole and
/// each part of it that `,` or `|` separates.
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
/// This is for a License Key, a sealed Human Confidence result, or its
/// transaction. Each secret is found as [`leave_out`] finds it. Where there is one, every run of 12 or more `*` is left out too, with
/// up to 4 characters after it, whatever they are, because that is how a
/// masked key is written.
///
/// The text comes back borrowed when there was nothing to hide or mask.
pub fn hide_with<'a, S: AsRef<str>>(text: &'a str, secrets: &[S]) -> Cow<'a, str> {
    hide_apart(text, secrets, &[] as &[&str])
}

/// As [`hide_with`] for `license_keys`, and then for `others`, being the other
/// values of a request, such as a sealed Human Confidence result.
///
/// The places of a License Key are found first, with each key in the value of a
/// `license`, `licence`, `licenseKey` or `licenseKeys` query parameter, whatever
/// it is, which is left out whole too. A match of one of `others`
/// that overlaps one is not left out. One that only touches it is left out on
/// its own.
pub fn hide_apart<'a, S: AsRef<str>, T: AsRef<str>>(
    text: &'a str,
    license_keys: &[S],
    others: &[T],
) -> Cow<'a, str> {
    let held = license_keys
        .iter()
        .any(|key| !key.as_ref().trim().is_empty());
    let mut keys = find(text, license_keys, held, &[]);
    collect_parameter_values(text, &LICENSE_KEY_PARAMETERS, &mut keys);
    // A value already left out whole stays as it is.
    keys.retain(|&(start, _)| !text[start..].starts_with(HIDDEN));
    join(&mut keys);
    let mut matches = find(text, others, false, &keys);
    // Text can be cleaned more than once, and what an earlier time wrote
    // stays as it is.
    let written: Vec<usize> = text.match_indices(HIDDEN).map(|(at, _)| at).collect();
    matches.retain(|&(start, end)| {
        let before = written.partition_point(|&at| at <= start);
        before == 0 || end > written[before - 1] + HIDDEN.len()
    });
    matches.extend(keys);
    let mut current = write_hidden(text, matches);
    if let Some(replaced) = redact_by_shape(&current) {
        current = Cow::Owned(replaced);
    }
    current
}

/// Leave `secrets` out of `text` whole, writing [`HIDDEN`] in place of each,
/// and leave everything else as it is.
///
/// Each secret is found in any letter case, as it is, escaped as in a JSON
/// string, percent-encoded as in a URL or a form, or with both, whichever of
/// its characters are encoded, and in JSON quoted in a JSON string. Every one
/// is looked for in the text as it came, and matches that overlap or touch
/// are left out as one. A secret that is only whitespace is ignored.
///
/// The text comes back borrowed when it holds none of them.
pub fn leave_out<'a, S: AsRef<str>>(text: &'a str, secrets: &[S]) -> Cow<'a, str> {
    write_hidden(text, find(text, secrets, false, &[]))
}

/// Put `matches` in order with the ones that overlap or touch joined.
fn join(matches: &mut Vec<(usize, usize)>) {
    matches.sort();
    matches.dedup_by(|next, last| {
        let joined = next.0 <= last.1;
        if joined {
            last.1 = last.1.max(next.1);
        }
        joined
    });
}

/// `text` with [`HIDDEN`] in place of each of `matches`, no two of which
/// overlap.
fn write_hidden(text: &str, mut matches: Vec<(usize, usize)>) -> Cow<'_, str> {
    if matches.is_empty() {
        return Cow::Borrowed(text);
    }
    matches.sort_unstable();
    let mut out = String::with_capacity(text.len());
    let mut copied = 0;
    for (start, end) in matches {
        out.push_str(&text[copied..start]);
        out.push_str(HIDDEN);
        copied = end;
    }
    out.push_str(&text[copied..]);
    Cow::Owned(out)
}

/// The ranges of the matches of `secrets` in `text`, in order, with the ones
/// that overlap or touch joined, and without any match that overlaps one of
/// `taken`, which is in order too.
///
/// The text is read as written, with its JSON escapes decoded, with any that
/// leaves decoded again, and each of those with its percent-encoding decoded
/// up to twice. Where `masked` is set, every masked key is found too, as
/// [`Reading::collect_masked`] finds it.
fn find<S: AsRef<str>>(
    text: &str,
    secrets: &[S],
    masked: bool,
    taken: &[(usize, usize)],
) -> Vec<(usize, usize)> {
    let mut matches = Vec::new();
    let secrets: Vec<String> = secrets
        .iter()
        .map(|secret| secret.as_ref().trim())
        .filter(|secret| !secret.is_empty() && secret.len() <= text.len())
        .map(str::to_owned)
        .collect();
    if secrets.is_empty() && !masked {
        return matches;
    }
    // Changing the case of ASCII alone keeps every byte in its place, so a
    // position in one text is the same position in the other.
    let written = Reading {
        text: text.to_ascii_lowercase().into_bytes(),
        escapes: Vec::new(),
        from: None,
    };
    let mut secrets: Vec<String> = secrets.iter().map(|s| s.to_ascii_lowercase()).collect();
    // Equal values are taken as one.
    secrets.sort_unstable();
    secrets.dedup();
    // A form writes a space as '+'.
    let spaced = secrets.iter().any(|secret| secret.contains(' '));
    let once = written.without_json_escapes();
    let twice = once.as_ref().and_then(Reading::without_json_escapes);
    for reading in std::iter::once(&written).chain(&once).chain(&twice) {
        reading.collect(&secrets, masked, taken, &mut matches);
        for marks in [&b"%"[..], &b"%+"[..]] {
            if marks.contains(&b'+') && !(spaced && reading.text.contains(&b'+')) {
                continue;
            }
            // The second time is for an address inside another address.
            let once = reading.without_percent_encoding(marks);
            let twice = once
                .as_ref()
                .and_then(|once| once.without_percent_encoding(b"%"));
            for decoded in once.iter().chain(&twice) {
                decoded.collect(&secrets, masked, taken, &mut matches);
            }
        }
    }
    matches
}

/// A text in lower case, as written or with its escapes decoded.
struct Reading<'a> {
    text: Vec<u8>,
    /// Where each decoded escape ends, in this reading and in the one it was
    /// decoded from, in order.
    escapes: Vec<(usize, usize)>,
    /// The reading this one was decoded from, or `None` for the text as
    /// written.
    from: Option<&'a Reading<'a>>,
}

impl Reading<'_> {
    /// This reading with its JSON escapes decoded, or `None` where it has
    /// none.
    fn without_json_escapes(&self) -> Option<Reading<'_>> {
        self.text
            .contains(&b'\\')
            .then(|| self.decode(b"\\", json_escape))
            .filter(|decoded| !decoded.escapes.is_empty())
    }

    /// This reading with the bytes percent-encoded after one of `marks`
    /// decoded, or `None` where it has none.
    fn without_percent_encoding(&self, marks: &[u8]) -> Option<Reading<'_>> {
        self.text
            .iter()
            .any(|byte| marks.contains(byte))
            .then(|| self.decode(marks, percent_escape))
            .filter(|decoded| !decoded.escapes.is_empty())
    }

    /// This reading with its escapes decoded. An escape starts with one of
    /// `marks`, and `read` adds what the one at the start of a text stands
    /// for and gives its length, or 0 where it is not one.
    fn decode(&self, marks: &[u8], read: fn(&[u8], &mut Vec<u8>) -> usize) -> Reading<'_> {
        let mut text = Vec::with_capacity(self.text.len());
        let mut escapes = Vec::new();
        let mut at = 0;
        while at < self.text.len() {
            if marks.contains(&self.text[at]) {
                let start = text.len();
                let length = read(&self.text[at..], &mut text);
                if length > 0 {
                    text[start..].make_ascii_lowercase();
                    at += length;
                    escapes.push((text.len(), at));
                    continue;
                }
            }
            text.push(self.text[at]);
            at += 1;
        }
        Reading {
            text,
            escapes,
            from: Some(self),
        }
    }

    /// Where in the text as written the place `at` of this reading is.
    fn place(&self, at: usize) -> usize {
        let Some(from) = self.from else {
            return at;
        };
        let before = self.escapes.partition_point(|&(decoded, _)| decoded <= at);
        from.place(match before.checked_sub(1).map(|last| self.escapes[last]) {
            Some((decoded, written)) => at - decoded + written,
            None => at,
        })
    }

    /// Add what [`Reading::collect_matches`] finds and, where `masked` is set,
    /// what [`Reading::collect_masked`] does, and put `matches` in order with
    /// the ones that overlap or touch joined.
    fn collect(
        &self,
        values: &[String],
        masked: bool,
        taken: &[(usize, usize)],
        matches: &mut Vec<(usize, usize)>,
    ) {
        // Joined after each value.
        for value in values {
            self.collect_matches(value.as_bytes(), taken, matches);
            join(matches);
        }
        if masked {
            self.collect_masked(matches);
            join(matches);
        }
    }

    /// Add the range in the text as written of every run of [`MASKED_RUN`] or
    /// more [`MASK`] characters with up to [`VISIBLE_CHARACTERS`] after it.
    fn collect_masked(&self, matches: &mut Vec<(usize, usize)>) {
        let text = &self.text;
        let mut end = 0;
        while let Some(before) = text[end..].iter().position(|&byte| byte == MASK as u8) {
            let start = end + before;
            end = start
                + text[start..]
                    .iter()
                    .take_while(|&&byte| byte == MASK as u8)
                    .count();
            if end - start < MASKED_RUN {
                continue;
            }
            let mut shown = end;
            for _ in 0..VISIBLE_CHARACTERS {
                shown = (shown + 1).min(text.len());
                // The rest of a character of more than one byte.
                while text.get(shown).is_some_and(|byte| byte & 0xc0 == 0x80) {
                    shown += 1;
                }
            }
            matches.push((self.place(start), self.place(shown)));
        }
    }

    /// Add the range in the text as written of every match of `value` that
    /// overlaps none of `taken`, the ones that overlap each other joined.
    fn collect_matches(
        &self,
        value: &[u8],
        taken: &[(usize, usize)],
        matches: &mut Vec<(usize, usize)>,
    ) {
        if value.len() > self.text.len() {
            return;
        }
        // For each part match, the longest shorter one that ends at the
        // same place.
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
        for (index, &byte) in self.text.iter().enumerate() {
            matched = next(&shorter, matched, byte);
            if matched < value.len() {
                continue;
            }
            let start = self.place(index + 1 - matched);
            let end = self.place(index + 1);
            matched = shorter[matched - 1];
            let after = taken.partition_point(|range| range.1 <= start);
            if taken.get(after).is_some_and(|range| range.0 < end) {
                continue;
            }
            match matches.last_mut() {
                Some(last) if last.0 <= start && start <= last.1 => {
                    last.1 = last.1.max(end);
                }
                _ => matches.push((start, end)),
            }
        }
    }
}

/// Read the JSON escape at the start of `text`, for [`Reading::decode`].
fn json_escape(text: &[u8], out: &mut Vec<u8>) -> usize {
    match text.get(1) {
        Some(&byte @ (b'"' | b'\\' | b'/')) => out.push(byte),
        Some(b'b') => out.push(0x08),
        Some(b'f') => out.push(0x0c),
        Some(b'n') => out.push(b'\n'),
        Some(b'r') => out.push(b'\r'),
        Some(b't') => out.push(b'\t'),
        Some(b'u') => {
            let Some(first) = unicode_escape(text) else {
                return 0;
            };
            let pair = unicode_escape(&text[6..])
                .and_then(|second| char::decode_utf16([first, second]).next())
                .and_then(Result::ok)
                .filter(|read| read.len_utf16() == 2);
            let read = pair
                .or_else(|| char::from_u32(first.into()))
                .unwrap_or(char::REPLACEMENT_CHARACTER);
            out.extend_from_slice(read.encode_utf8(&mut [0; 4]).as_bytes());
            return if pair.is_some() { 12 } else { 6 };
        }
        _ => return 0,
    }
    2
}

/// The number the `\u` escape at the start of `text` holds.
fn unicode_escape(text: &[u8]) -> Option<u16> {
    let digits = text.get(..6)?.strip_prefix(b"\\u")?;
    digits.iter().try_fold(0, |number: u16, &digit| {
        Some(number << 4 | u16::from(hex_digit(digit)?))
    })
}

/// Read the percent-encoded byte at the start of `text`, or the '+' a form
/// writes for a space, for [`Reading::decode`].
fn percent_escape(text: &[u8], out: &mut Vec<u8>) -> usize {
    match *text {
        [b'+', ..] => {
            out.push(b' ');
            1
        }
        [_, high, low, ..] => match (hex_digit(high), hex_digit(low)) {
            (Some(high), Some(low)) => {
                out.push(high << 4 | low);
                3
            }
            _ => 0,
        },
        _ => 0,
    }
}

/// The value of a hexadecimal digit.
fn hex_digit(digit: u8) -> Option<u8> {
    char::from(digit).to_digit(16).map(|value| value as u8)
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
    collect_parameter_values(text, &CREDENTIAL_PARAMETERS, &mut ranges);
    collect_route_segments(text, &mut ranges);
    collect_key_shaped_runs(text, &mut ranges);
    // A value already left out whole stays as it is.
    ranges.retain(|&(start, _)| !text[start..].starts_with(HIDDEN));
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

/// Find each key in the value of every query parameter with one of `names`,
/// which are in lower case.
fn collect_parameter_values(text: &str, names: &[&str], ranges: &mut Vec<(usize, usize)>) {
    let lowered = text.to_ascii_lowercase();
    for name in names {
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

    /// Fail where `text` holds any four characters of `key` in a row.
    fn assert_no_part_of(text: &str, key: &str) {
        for start in 0..=key.len() - 4 {
            let part = &key[start..start + 4];
            assert!(!text.contains(part), "'{part}' of the key is in: {text}");
        }
    }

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
    fn a_license_parameter_value_is_masked_whatever_the_spelling() {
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
    fn a_license_parameter_value_is_hidden_whole_whatever_else_is_left_out() {
        for name in ["license", "licence", "licenseKey", "LicenseKeys"] {
            for other in ["e", "=", "T", name] {
                let shown = |text: &str| {
                    hide_apart(text, &[] as &[&str], &[other])
                        .into_owned()
                        .replace(HIDDEN, "#")
                };
                let text = shown(&format!("a {name}=TESTKEY1234&b"));
                assert!(text.ends_with("#&b"), "{name}, {other}: {text}");
                for part in ["STK", "Y1234", "1234"] {
                    assert!(!text.contains(part), "{name}, {other}: {text}");
                }
            }
        }
        assert_eq!(
            hide_apart(
                "?LicenseKeys=TESTKEY1234|OTHERKEY5678&a=b",
                &["KEY1234"],
                &["|"]
            ),
            "?LicenseKeys=(hidden)(hidden)(hidden)&a=b"
        );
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

    /// The text is the same for every other value that overlaps the key, in
    /// any form.
    #[test]
    fn the_text_is_the_same_for_every_value_that_overlaps_the_key() {
        let key = "TESTKEY/NOTREAL1234";
        let (before, after) = ("Sorry. The key is ", " for this account, sorry");
        let same_length = |part: &str| {
            let letters: String = part.chars().map(|_| 'Z').collect();
            [part.to_owned(), letters]
        };
        let check = |text: &str, key: &str, sealed: &str, expected: &str| {
            let shown = hide_apart(text, &[key], &[sealed]);
            assert_no_part_of(&shown, key);
            assert_eq!(shown, expected, "{sealed}");
        };
        for (written, key) in [
            (key, key),
            (r"TESTKEY\/NOTREAL\u00311234", "TESTKEY/NOTREAL11234"),
            ("TESTKEY%2fNOTREAL1234", key),
        ] {
            let text = format!("{before}{written}{after}");
            let shown = format!("{before}(hidden){after}");
            for count in 1..=key.len() {
                for part in same_length(&key[..count]) {
                    for sealed in [
                        format!("{before}{part}"),
                        format!("is {}", percent_encode(&part)),
                        format!("is {}", part.replace('/', r"\/")),
                    ] {
                        check(&text, key, &sealed, &shown);
                    }
                }
                for part in same_length(&key[key.len() - count..]) {
                    for sealed in [format!("{part}{after}"), format!("{part} for")] {
                        check(&text, key, &sealed, &shown);
                    }
                }
            }
            for part in same_length(key) {
                check(&text, key, &format!("is {part} for"), &shown);
                check(&text, key, &part, &shown);
            }
        }
    }

    /// Of the matches of a value that overlaps itself, only those that
    /// overlap the key stay in the text.
    #[test]
    fn only_the_matches_clear_of_the_key_are_left_out() {
        for (text, key, value, expected) in [
            // A match overlaps the start of the key.
            (
                "aaaaaaaaaaaaaaaaaaKEY1234 b",
                "aKEY1234",
                "aaaaaaaaa",
                "(hidden)(hidden) b",
            ),
            // A match overlaps the end of the key.
            (
                "b 1234KEYaaaaaaaaaaa",
                "1234KEYa",
                "aaaaaaaaa",
                "b (hidden)(hidden)",
            ),
            // Two matches overlap each other, and one the key as well.
            ("xabababKEY", "bKEY", "abab", "x(hidden)a(hidden)"),
            // A value that touches the key is left out on its own.
            ("SEALEDKEYONE", "KEYONE", "SEALED", "(hidden)(hidden)"),
        ] {
            let shown = hide_apart(text, &[key], &[value]);
            assert_no_part_of(&shown, key);
            assert_eq!(shown, expected);
        }
        for key in ["aKEY1234", "1234KEYa", "KEY1234"] {
            let shown = hide_apart(&format!("aaaa{key}aaaa, aaa"), &[key], &["aa"]).into_owned();
            assert_no_part_of(&shown, key);
            assert_eq!(shown, "(hidden)(hidden)(hidden), (hidden)");
        }
        assert_eq!(hide_with("is abcabcabc.", &["abcabc"]), "is (hidden).");
        assert_eq!(
            hide_with("a KEYONEKEYTWO b", &["KEYONE", "KEYTWO"]),
            "a (hidden) b"
        );
    }

    #[test]
    fn a_value_is_hidden_beside_text_that_is_almost_the_same() {
        let run = "a".repeat(800);
        let part = "a".repeat(200);
        let pairs = "ab".repeat(100);
        for (sealed, almost) in [
            (format!("{}b{}", &part[..100], &part[..100]), &run),
            (format!("ab{part}"), &run),
            (format!("{part}b"), &run),
            (format!("{pairs}a"), &format!("{pairs}b").repeat(4)),
            ("Ab1.".repeat(50), &"ab1,".repeat(200)),
            ("+".repeat(200), &"+-".repeat(400)),
        ] {
            let text = format!("Refused secret+key123 and {sealed} {almost}");
            let shown = hide_apart(&text, &["SECRET+KEY123"], &[&sealed]);
            let expected = format!("Refused (hidden) and (hidden) {almost}");
            assert!(shown == expected.as_str(), "{}", &sealed[..4]);
        }
    }

    /// Each reading of the text, and the exact part of it that is replaced.
    #[test]
    fn a_value_is_found_whichever_of_its_characters_are_escaped() {
        for (text, key) in [
            (r"SECRET\u002BKEY", "SECRET+KEY"),
            (r"\u0053ECRET\u002bKE\u0059", "SECRET+KEY"),
            (r"a\/b\u002Bc-value", "a/b+c-value"),
            ("a%2fb%3dc-value", "a/b=c-value"),
            (r"a%2fb\u003dc\u002Dvalue", "a/b=c-value"),
            (r"a\u00252fb=c-value", "a/b=c-value"),
            (r"SECRET\\u002BKEY", "SECRET+KEY"),
            (r"\\u0053ECRET\\\/KEY", "SECRET/KEY"),
            (r#"q\"b\\\b\f\n\r\tz"#, "q\"b\\\u{8}\u{c}\n\r\tz"),
            (r"k\u00e9y%C3%A9", "k\u{e9}y\u{e9}"),
            (r"k\ud83d\ude00\ud83dy", "k\u{1f600}\u{fffd}y"),
            ("a%252Fb%253dc-value", "a/b=c-value"),
            ("SECRET%2DKEY%41", "SECRET-KEYA"),
            ("two+words%2B1", "two words+1"),
            ("two%20words+1", "two words+1"),
        ] {
            let text = format!("é Refused {text}, é \\u12 %zz %");
            assert_eq!(
                leave_out(&text, &[key]),
                "é Refused (hidden), é \\u12 %zz %"
            );
        }
        let text = r"SECRET\u002CKEY and SECRET%2CKEY and SECRET KEY";
        assert!(matches!(leave_out(text, &["SECRET+KEY"]), Cow::Borrowed(_)));
    }

    /// The text is the same for any characters after the run, and for any other
    /// value beside it.
    #[test]
    fn a_masked_key_is_left_out_whatever_characters_follow_it() {
        let key = "SECRET+KEY123456";
        let stars = mask(key).replace("3456", "");
        for shown in [
            "3456",
            "3457",
            "zzzz",
            "éüñ€",
            r"3\/56",
            r"\u0033456",
            "%33456",
        ] {
            let text = format!("no route for x{stars}{shown}, sorry");
            let others = ["none", "****3456", "x************3456", "3456, sorry"];
            for other in others {
                assert_eq!(
                    hide_apart(&text, &[key], &[other]),
                    "no route for x(hidden), sorry",
                    "{shown} {other}"
                );
            }
        }
        let text = format!("{stars}3456");
        // A masked key is left out whatever the License Key is.
        assert_eq!(hide_with(&text, &["a key longer than this text"]), HIDDEN);
        assert_eq!(hide_with(&text[..stars.len() + 2], &[key]), HIDDEN);
        assert_eq!(hide_with(&text[1..], &[key]), text[1..]);
        assert_eq!(hide_with(&text, &[" "]), text);
        assert_eq!(leave_out(&text, &[key]), text);
        assert_eq!(hide_with(&format!("{text}{text}"), &[key]), HIDDEN);
    }

    #[test]
    fn a_value_after_escaped_characters_is_hidden() {
        for escape in [r"\u0061", r"\/", "%61", r"\u0025", "+", "*"] {
            let text = escape.repeat(2_000 / escape.len()) + " SECRET KEY";
            let sealed = "a".repeat(200) + "b c";
            let shown = hide_with(&text, &["SECRET KEY", &sealed]);
            // A run of `*` is a masked key, and joins the key it reaches.
            let expected = match escape {
                "*" => HIDDEN.to_owned(),
                _ => text.replace("SECRET KEY", HIDDEN),
            };
            assert!(shown == expected.as_str(), "{escape}");
        }
    }

    #[test]
    fn repeated_keys_are_masked_by_shape() {
        let part = "*".repeat(3) + "//b/key/";
        for (text, expected) in [
            (
                "license=".repeat(200),
                format!("license={}nse=", "*".repeat(1_588)),
            ),
            (
                "a://b/key/c".repeat(200),
                format!("a://b/key/{}*", part.repeat(199)),
            ),
        ] {
            assert!(redact(&text) == expected.as_str());
        }
    }

    #[test]
    fn a_value_that_is_not_in_the_text_changes_nothing() {
        let sealed = "a+".repeat(500);
        assert_eq!(
            hide_apart("a* key1234", &["KEY1234"], &[&sealed]),
            "a* (hidden)"
        );
    }

    #[test]
    fn equal_values_are_taken_as_one() {
        let equal = ["secret", " SECRET ", "Secret", "secret"];
        for (text, expected) in [("xxx", "xxx"), ("x Secret, x", "x (hidden), x")] {
            assert_eq!(leave_out(text, &["secret"]), expected);
            assert_eq!(leave_out(text, &equal), expected);
        }
    }

    /// A `\` or a `%` that starts no escape is read as it is.
    #[test]
    fn a_mark_that_starts_no_escape_is_read_as_it_is() {
        for (text, expected) in [
            ("xxxx", "xxxx"),
            (r"%xxxx\", r"%xxxx\"),
            (r"%xx a b xx\", r"%xx (hidden) xx\"),
        ] {
            assert_eq!(leave_out(text, &["a b"]), expected);
        }
    }

    /// Places that overlap are joined, for one value whose matches overlap and
    /// for several values found in one place.
    #[test]
    fn places_that_overlap_are_joined() {
        let run = "a".repeat(1000);
        assert_eq!(leave_out(&run, &["aa"]), HIDDEN);

        let words = "abcdefgh.".repeat(500);
        let values: Vec<&str> = (2..=8).map(|end| &"abcdefgh"[..end]).collect();
        assert_eq!(leave_out(&words, &values), "(hidden).".repeat(500));
    }

    /// What is written in place of a key is not searched for another value.
    #[test]
    fn a_value_that_is_a_piece_of_the_placeholder_is_not_found_in_it() {
        let key = "TESTKEY/NOTREAL1234";
        for sealed in ["hidden", "(hidden)", "(hid", "dd", "n)"] {
            let shown = hide_apart(&format!("Refused {key}."), &[key], &[sealed]).into_owned();
            assert_no_part_of(&shown, key);
            assert_eq!(shown, "Refused (hidden).", "{sealed}");
            assert_eq!(hide_apart(&shown, &[key], &[sealed]), shown, "{sealed}");
        }
    }

    #[test]
    fn a_value_already_left_out_stays_as_it_is() {
        let text = "?license=SECRET1234&a=b, /key/x, hidden d";
        let once = hide_apart(text, &["SECRET1234"], &["d"]).into_owned();
        assert_eq!(once, "?license=(hidden)&a=b, /key/x, hi(hidden)en (hidden)");
        assert_eq!(hide_apart(&once, &["SECRET1234"], &["d"]), once);
        let url = "https://a.test/key/SECRET1234/b";
        assert_eq!(
            hide_with(url, &["SECRET1234"]),
            "https://a.test/key/(hidden)/b"
        );
    }

    #[test]
    fn a_setting_gives_itself_and_each_part_of_it() {
        for (setting, keys) in [
            ("KEY1", vec!["KEY1"]),
            (
                "KEY1, KEY2|KEY3",
                vec!["KEY1, KEY2|KEY3", "KEY1", "KEY2", "KEY3"],
            ),
            (",KEY1,|,", vec![",KEY1,|,", "KEY1"]),
        ] {
            assert_eq!(license_keys(setting), keys);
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
