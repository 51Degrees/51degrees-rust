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

//! Settles the scheme a signed request was made with, `http` or `https`, from
//! the evidence and the settings.

use std::collections::HashSet;

use fiftyone_pipeline_core::constants::{EVIDENCE_PROTOCOL_KEY, EVIDENCE_REQUEST_SCHEME_KEY};
use fiftyone_pipeline_core::Evidence;

use crate::signature_base::trim_white_space;

pub(crate) const HTTP: &str = "http";
pub(crate) const HTTPS: &str = "https";

const FORWARDED_KEY: &str = "header.forwarded";
const ORIGIN_PROTO_KEY: &str = "header.x-origin-proto";
const FORWARDED_PROTO_KEY: &str = "header.x-forwarded-proto";

/// The headers a gateway can give the scheme it was called with in.
pub(crate) const GATEWAY_KEYS: [&str; 3] = [FORWARDED_KEY, ORIGIN_PROTO_KEY, FORWARDED_PROTO_KEY];

/// What one source of the scheme says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Given {
    /// It gives no scheme, so the next source is read.
    Nothing,
    /// It is there and does not settle the scheme.
    Unknown,
    Scheme(&'static str),
}

/// `http` or `https` where `text` is one of them in any ASCII letter case.
fn exact_scheme(text: &str) -> Given {
    [HTTP, HTTPS]
        .into_iter()
        .find(|scheme| text.eq_ignore_ascii_case(scheme))
        .map_or(Given::Unknown, Given::Scheme)
}

/// The same, without regard to the spaces and tabs around it.
fn scheme_of(text: &str) -> Given {
    exact_scheme(trim_white_space(text))
}

/// The scheme of a request that arrived here with its own signature, or
/// `None` where it is not known. RFC 9112 section 3.3 has a server use the
/// scheme its configuration fixes or the one a trusted gateway gives, and
/// otherwise the scheme of the connection.
/// See <https://www.rfc-editor.org/rfc/rfc9112#section-3.3>
pub(crate) fn request_scheme(
    evidence: &Evidence,
    fixed_scheme: Option<&'static str>,
    trust_forwarded_evidence: bool,
) -> Option<&'static str> {
    if fixed_scheme.is_some() {
        return fixed_scheme;
    }
    if trust_forwarded_evidence {
        match gateway_scheme(evidence) {
            Given::Nothing => {}
            given => return known(given),
        }
    }
    if let Some(connection) = evidence.get(EVIDENCE_REQUEST_SCHEME_KEY) {
        return known(scheme_of(connection));
    }
    // A web integration can take the protocol from one of these headers, so
    // beside one of them it does not say what the connection was.
    if GATEWAY_KEYS.iter().any(|key| evidence.contains_key(key)) {
        return None;
    }
    given_scheme(evidence.get(EVIDENCE_PROTOCOL_KEY))
}

/// The scheme one evidence value gives, or `None` where it is missing or is
/// neither scheme. A forwarded signature is checked with its `query.protocol`
/// read this way and nothing else, because the rest describes the request to
/// this server.
pub(crate) fn given_scheme(value: Option<&str>) -> Option<&'static str> {
    known(scheme_of(value?))
}

fn known(given: Given) -> Option<&'static str> {
    match given {
        Given::Scheme(scheme) => Some(scheme),
        Given::Nothing | Given::Unknown => None,
    }
}

/// What the headers that are there give together. Two different schemes settle
/// nothing, and neither does a header that gives none it should have.
fn gateway_scheme(evidence: &Evidence) -> Given {
    let headers = [
        evidence.get(FORWARDED_KEY).map(forwarded_scheme),
        // A list is neither scheme.
        evidence.get(ORIGIN_PROTO_KEY).map(scheme_of),
        // Each gateway adds its value after those there already, so the last
        // is the one the nearest gateway wrote, an empty one included.
        evidence
            .get(FORWARDED_PROTO_KEY)
            .map(|list| scheme_of(list.rsplit(',').next().unwrap_or_default())),
    ];
    headers
        .into_iter()
        .flatten()
        .filter(|given| *given != Given::Nothing)
        .reduce(|first, next| if first == next { first } else { Given::Unknown })
        .unwrap_or(Given::Nothing)
}

/// The scheme the last element of a `Forwarded` header gives. RFC 7239
/// section 4 has each proxy add its element after those already there, so the
/// last is the one the nearest gateway wrote. Empty elements are ignored, as
/// RFC 9110 section 5.6.1.2 has it. The header is read once from its start to
/// its end, and one that is empty or cannot be read settles nothing.
/// See <https://www.rfc-editor.org/rfc/rfc7239#section-4>
pub(crate) fn forwarded_scheme(header: &str) -> Given {
    let mut last = Given::Unknown;
    let mut rest = header;
    loop {
        rest = skip_white_space(rest);
        let start = rest.len();
        let mut names = HashSet::new();
        let mut element = Given::Nothing;
        loop {
            if let Some((name, value, after)) = forwarded_pair(rest) {
                let name = name.to_ascii_lowercase();
                if name == "proto" {
                    // White space inside quotes is part of the value.
                    element = exact_scheme(&value);
                }
                if !names.insert(name) {
                    return Given::Unknown;
                }
                rest = after;
            }
            match rest.strip_prefix(';') {
                Some(after) => rest = after,
                None => break,
            }
        }
        if rest.len() < start {
            last = element;
        }
        rest = skip_white_space(rest);
        if rest.is_empty() {
            return last;
        }
        match rest.strip_prefix(',') {
            Some(after) => rest = after,
            None => return Given::Unknown,
        }
    }
}

fn skip_white_space(text: &str) -> &str {
    text.trim_start_matches([' ', '\t'])
}

/// The name and value of the `forwarded-pair` `text` starts with, and the
/// text after it. The value is a token or a quoted string, with nothing around
/// the equals sign.
fn forwarded_pair(text: &str) -> Option<(&str, String, &str)> {
    let (name, rest) = token(text)?;
    let rest = rest.strip_prefix('=')?;
    let Some(quoted) = rest.strip_prefix('"') else {
        let (value, rest) = token(rest)?;
        return Some((name, value.to_owned(), rest));
    };
    let mut value = String::new();
    let mut characters = quoted.chars();
    loop {
        let character = match characters.next()? {
            '"' => return Some((name, value, characters.as_str())),
            '\\' => characters.next()?,
            character => character,
        };
        // What RFC 9110 section 5.6.4 allows between the quotes. A field
        // value's bytes above ASCII are the characters to U+00FF.
        if !matches!(character, '\t' | ' '..='~' | '\u{80}'..='\u{ff}') {
            return None;
        }
        value.push(character);
    }
}

/// The token of RFC 9110 section 5.6.2 that `text` starts with, and the text
/// after it.
fn token(text: &str) -> Option<(&str, &str)> {
    let end = text
        .find(|character: char| {
            !character.is_ascii_alphanumeric() && !"!#$%&'*+-.^_`|~".contains(character)
        })
        .unwrap_or(text.len());
    (end > 0).then(|| text.split_at(end))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_forwarded_header_gives_the_scheme_of_its_last_element() {
        for (header, expected) in [
            ("proto=https", Given::Scheme(HTTPS)),
            ("proto=http, proto=https", Given::Scheme(HTTPS)),
            ("Proto=\"HTTP\"", Given::Scheme(HTTP)),
            ("proto=https, for=a", Given::Nothing),
            ("proto=https, ,", Given::Scheme(HTTPS)),
            ("", Given::Unknown),
            (" , ,", Given::Unknown),
            (";", Given::Nothing),
            ("proto=https;", Given::Scheme(HTTPS)),
            (";;proto=https;;for=a", Given::Scheme(HTTPS)),
            ("\t proto=https \t", Given::Scheme(HTTPS)),
            ("for=a proto=https", Given::Unknown),
            ("for=a; proto=https", Given::Unknown),
            ("proto =https", Given::Unknown),
            ("for=\"a,b;c\";proto=http", Given::Scheme(HTTP)),
            ("for=\"a\\\"b\";proto=http", Given::Scheme(HTTP)),
            ("proto=\"ht\\tp\"", Given::Scheme(HTTP)),
            ("proto=\"https\\\"", Given::Unknown),
            ("proto=\"https", Given::Unknown),
            ("proto=\"https \"", Given::Unknown),
            ("proto=\"\"", Given::Unknown),
            ("proto=", Given::Unknown),
            ("=https", Given::Unknown),
            ("proto=ftp", Given::Unknown),
            ("proto=https;PROTO=https", Given::Unknown),
            ("for=a;for=b;proto=https", Given::Unknown),
            ("for=a;for=b, proto=https", Given::Unknown),
            ("bad element, proto=https", Given::Unknown),
            ("proto=https\n", Given::Unknown),
            ("for=\"\u{e9}\";proto=https", Given::Scheme(HTTPS)),
            ("for=\"\u{20ac}\";proto=https", Given::Unknown),
            ("for=\"\u{7f}\";proto=https", Given::Unknown),
            ("proto=http\u{17f}", Given::Unknown),
            ("proto=\"http\u{17f}\"", Given::Unknown),
        ] {
            assert_eq!(forwarded_scheme(header), expected, "{header:?}");
        }
    }

    #[test]
    fn a_long_forwarded_header_is_read_to_its_end() {
        let names: Vec<String> = (0..20_000).map(|number| format!("n{number}=v")).collect();
        let names = names.join(";");
        let escapes = "\\a".repeat(20_000);
        for (header, expected) in [
            (format!("{names}, proto=https"), Given::Scheme(HTTPS)),
            (format!("{names};proto=https"), Given::Scheme(HTTPS)),
            (format!("{names};n7=v"), Given::Unknown),
            (
                format!("{}proto=https", ", ".repeat(20_000)),
                Given::Scheme(HTTPS),
            ),
            (format!("for=\"{escapes}\""), Given::Nothing),
            (format!("for=\"{escapes}"), Given::Unknown),
        ] {
            assert_eq!(forwarded_scheme(&header), expected);
        }
    }
}
