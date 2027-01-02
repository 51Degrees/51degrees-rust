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

//! Reads the `Signature-Agent` header, whose members say where each agent's
//! keys are.

use std::net::Ipv6Addr;
use std::rc::Rc;

use url::Url;

use crate::codec;
use crate::constants::{
    AGENT_TYPE_CIMD, AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, DIRECTORY_MEDIA_TYPE,
    DIRECTORY_PATH,
};
use crate::structured_field::{parse_item, Dictionary, Item, Member};

/// The text before the media type of a `data:` URI.
const DATA_SCHEME_PREFIX: &str = "data:";

/// The text that marks a `data:` URI's content as base64.
const BASE64_MARKER: &str = ";base64";

/// One `Signature-Agent` member.
#[derive(Debug, Clone)]
pub(crate) struct SignatureAgentEntry {
    /// The dictionary key, empty for the older bare string form.
    pub(crate) label: String,
    /// The member value exactly as the agent sent it.
    pub(crate) value: String,
    /// One of `directory`, `jwks_uri` and `cimd`.
    pub(crate) agent_type: String,
    /// The address the keys are fetched from, absent for an inline key set.
    pub(crate) key_url: Option<String>,
    /// A key set carried in a `data:` URI.
    pub(crate) inline_directory: Option<Vec<u8>>,
}

/// Read the header. Returns `None` where the header, or any member of it,
/// cannot be read, which reports `Malformed`. `read` reads the header as a
/// dictionary.
pub(crate) fn parse_signature_agents(
    header: &str,
    allow_legacy_form: bool,
    read: impl FnOnce() -> Option<Rc<Dictionary>>,
) -> Option<Vec<SignatureAgentEntry>> {
    let trimmed = header.trim();
    if trimmed.starts_with('"') {
        // The bare quoted string form the earlier drafts used.
        if !allow_legacy_form {
            return None;
        }
        let item = parse_item(trimmed)?;
        return Some(vec![create(String::new(), &item)?]);
    }
    read()?
        .members()
        .iter()
        .map(|(label, member)| match member {
            Member::Item(item) => create(label.clone(), item),
            Member::InnerList(..) => None,
        })
        .collect()
}

fn create(label: String, item: &Item) -> Option<SignatureAgentEntry> {
    let value = item.as_string()?;
    // Only an absent type is the default. One of any kind but a String or a
    // Token names no type.
    let agent_type = match item.parameter("type") {
        Some(_) => item.string_parameter("type")?,
        None => AGENT_TYPE_DIRECTORY,
    };
    if !matches!(
        agent_type,
        AGENT_TYPE_DIRECTORY | AGENT_TYPE_JWKS_URI | AGENT_TYPE_CIMD
    ) {
        return None;
    }
    // A directory may be carried inline in a data: URI, which needs no
    // fetch at all.
    if starts_with_ignore_case(value, DATA_SCHEME_PREFIX) {
        if agent_type != AGENT_TYPE_DIRECTORY {
            return None;
        }
        return Some(SignatureAgentEntry {
            label,
            value: value.to_owned(),
            agent_type: agent_type.to_owned(),
            key_url: None,
            inline_directory: Some(decode_data_uri(value)?),
        });
    }
    let uri = HttpsUri::parse(value)?;
    let key_url = if agent_type == AGENT_TYPE_DIRECTORY {
        // The member carries an origin and nothing else. The well known path
        // is joined on as text, so a member ending in '?' or '#' would
        // otherwise turn it into a query or a fragment and let the sender
        // choose the whole address fetched.
        if uri.has_user_info || !matches!(uri.rest, "" | "/") {
            return None;
        }
        format!("{}{DIRECTORY_PATH}", uri.origin())
    } else {
        value.to_owned()
    };
    Some(SignatureAgentEntry {
        label,
        value: value.to_owned(),
        agent_type: agent_type.to_owned(),
        key_url: Some(key_url),
        inline_directory: None,
    })
}

/// The scheme an address must have, with the slashes before its host. A key
/// fetched over plain HTTP proves nothing about the agent, so HTTPS is
/// required even though the protocol draft allows HTTP.
const HTTPS_PREFIX: &str = "https://";

/// An `https` URI, checked as it is written. A URL parser changes the text to
/// something it can read, by dropping spaces, turning a backslash into a
/// slash, and removing the dots from a path, so it can't say what was sent.
/// See <https://www.rfc-editor.org/rfc/rfc3986#appendix-A>
struct HttpsUri<'a> {
    /// The whole text.
    text: &'a str,
    /// Whether an '@' ends a user part, which may be empty.
    has_user_info: bool,
    /// The path, the query, and the fragment, being all that follows the
    /// host and the port.
    rest: &'a str,
}

impl<'a> HttpsUri<'a> {
    /// Read the text, or `None` where it isn't an `https` URI with a host.
    fn parse(text: &'a str) -> Option<Self> {
        if !starts_with_ignore_case(text, HTTPS_PREFIX) {
            return None;
        }
        let after = &text[HTTPS_PREFIX.len()..];
        let end = after.find(['/', '?', '#']).unwrap_or(after.len());
        let (authority, rest) = after.split_at(end);
        let (user_info, host_and_port) = match authority.rsplit_once('@') {
            Some((user_info, host_and_port)) => (Some(user_info), host_and_port),
            None => (None, authority),
        };
        let (path_and_query, fragment) = rest.split_once('#').unwrap_or((rest, ""));
        let readable = is_host_and_port(host_and_port)
            && holds_only(user_info.unwrap_or_default(), b":")
            && holds_only(path_and_query, b":@/?")
            && holds_only(fragment, b":@/?");
        readable.then_some(HttpsUri {
            text,
            has_user_info: user_info.is_some(),
            rest,
        })
    }

    /// The scheme, the host, and the port, in the form the parser gives them,
    /// or as written, in lower case, for a host the parser doesn't read.
    fn origin(&self) -> String {
        match Url::parse(self.text) {
            Ok(url) => url.origin().ascii_serialization(),
            Err(_) => self.text[..self.text.len() - self.rest.len()].to_ascii_lowercase(),
        }
    }
}

/// Whether the text is a host, being a name or an IPv6 address in square
/// brackets with no zone, and then a port where there is one.
fn is_host_and_port(text: &str) -> bool {
    if let Some(after) = text.strip_prefix('[') {
        return after
            .split_once(']')
            .is_some_and(|(address, port)| address.parse::<Ipv6Addr>().is_ok() && is_port(port));
    }
    let (name, port) = text.split_at(text.find(':').unwrap_or(text.len()));
    is_host_name(name) && is_port(port)
}

/// The most characters a label of a host name may have.
const MAXIMUM_LABEL_LENGTH: usize = 63;

/// Whether the text is one or more labels with a dot between them, and at
/// most one dot at the end. A label is a letter or a digit, and then letters,
/// digits, hyphens, and underscores. An IPv4 address has the same form.
fn is_host_name(text: &str) -> bool {
    text.strip_suffix('.')
        .unwrap_or(text)
        .split('.')
        .all(|label| {
            label.len() <= MAXIMUM_LABEL_LENGTH
                && label.starts_with(|first: char| first.is_ascii_alphanumeric())
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
        })
}

/// Whether the text is empty, or a colon and a port of at most 65535. The
/// digits may be left out, which is the default port.
fn is_port(text: &str) -> bool {
    let Some(digits) = text.strip_prefix(':') else {
        return text.is_empty();
    };
    let number = digits.trim_start_matches('0');
    digits.bytes().all(|byte| byte.is_ascii_digit())
        && (number.is_empty() || number.parse::<u16>().is_ok())
}

/// Whether the text holds only the characters RFC 3986 calls unreserved and
/// sub-delims, bytes written as '%' and two hexadecimal digits, and `also`.
fn holds_only(text: &str, also: &[u8]) -> bool {
    let mut bytes = text.bytes();
    while let Some(byte) = bytes.next() {
        let allowed = if byte == b'%' {
            [bytes.next(), bytes.next()]
                .into_iter()
                .all(|digit| digit.is_some_and(|digit| digit.is_ascii_hexdigit()))
        } else {
            byte.is_ascii_alphanumeric()
                || b"-._~!$&'()*+,;=".contains(&byte)
                || also.contains(&byte)
        };
        if !allowed {
            return false;
        }
    }
    true
}

/// The content of a `data:` URI, which must state the key directory media
/// type, because an empty one means `text/plain`.
fn decode_data_uri(value: &str) -> Option<Vec<u8>> {
    let comma = value.find(',')?;
    let mut metadata = value.get(DATA_SCHEME_PREFIX.len()..comma)?;
    let payload = &value[comma + 1..];
    let is_base64 = ends_with_ignore_case(metadata, BASE64_MARKER);
    if is_base64 {
        metadata = &metadata[..metadata.len() - BASE64_MARKER.len()];
    }
    if !starts_with_ignore_case(metadata, DIRECTORY_MEDIA_TYPE) {
        return None;
    }
    // The media type ends there, or its parameters follow.
    if !matches!(
        metadata.as_bytes().get(DIRECTORY_MEDIA_TYPE.len()),
        None | Some(b';')
    ) {
        return None;
    }
    if is_base64 {
        codec::decode_standard(payload)
    } else {
        Some(percent_encoding::percent_decode_str(payload).collect())
    }
}

fn starts_with_ignore_case(text: &str, prefix: &str) -> bool {
    text.len() >= prefix.len()
        && text.as_bytes()[..prefix.len()].eq_ignore_ascii_case(prefix.as_bytes())
}

fn ends_with_ignore_case(text: &str, suffix: &str) -> bool {
    text.len() >= suffix.len()
        && text.as_bytes()[text.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structured_field::parse_dictionary;

    fn parse(header: &str, allow_legacy_form: bool) -> Option<Vec<SignatureAgentEntry>> {
        parse_signature_agents(header, allow_legacy_form, || {
            parse_dictionary(header).map(Rc::new)
        })
    }

    #[test]
    fn a_directory_member_resolves_to_the_well_known_path() {
        let agents = parse("agent1=\"https://Signer.Example.com\"", true).unwrap();
        assert_eq!(agents[0].label, "agent1");
        assert_eq!(agents[0].value, "https://Signer.Example.com");
        assert_eq!(
            agents[0].key_url.as_deref(),
            Some("https://signer.example.com/.well-known/http-message-signatures-directory")
        );
    }

    #[test]
    fn a_directory_member_must_be_a_bare_https_origin() {
        for header in [
            "a=\"https://signer.example/keys\"",
            "a=\"https://signer.example/?\"",
            "a=\"https://signer.example/#\"",
            "a=\"https://user@signer.example\"",
            "a=\"http://signer.example\"",
            "a=\"https://signer.example\";type=other",
            "a=(\"https://signer.example\")",
        ] {
            assert!(parse(header, true).is_none(), "{header}");
        }
    }

    #[test]
    fn a_jwks_uri_member_is_fetched_as_given() {
        let agents = parse("a=\"https://signer.example/k?x=1\";type=jwks_uri", true).unwrap();
        assert_eq!(agents[0].agent_type, AGENT_TYPE_JWKS_URI);
        assert_eq!(
            agents[0].key_url.as_deref(),
            Some("https://signer.example/k?x=1")
        );
    }

    #[test]
    fn the_older_bare_string_form_is_read_only_where_allowed() {
        let agents = parse(" \"https://signer.example\"", true).unwrap();
        assert_eq!(agents[0].label, "");
        assert!(parse("\"https://signer.example\"", false).is_none());
    }

    #[test]
    fn an_inline_directory_needs_the_directory_media_type() {
        let header = "a=\"data:application/http-message-signatures-directory+json;base64,e30=\"";
        let agents = parse(header, true).unwrap();
        assert_eq!(agents[0].inline_directory.as_deref(), Some(&b"{}"[..]));
        assert!(agents[0].key_url.is_none());
        assert!(parse("a=\"data:,%7B%7D\"", true).is_none());
    }

    /// An address is read as it is written, so one a URL parser would first
    /// put right makes the header unreadable. A directory member is an origin
    /// with at most the path '/' and no user part.
    #[test]
    fn a_directory_address_is_read_as_it_is_written() {
        for (address, key_origin) in [
            ("https://a.test", "https://a.test"),
            ("HTTPS://A.test/", "https://a.test"),
            ("https://a.test:", "https://a.test"),
            ("https://a.test:0443", "https://a.test"),
            ("https://a.test:8443", "https://a.test:8443"),
            ("https://a.test:65535", "https://a.test:65535"),
            ("https://a_b.c-.d.", "https://a_b.c-.d."),
            ("https://XN--a.test/", "https://xn--a.test"),
            ("https://1.2.3.256", "https://1.2.3.256"),
            ("https://8.8.8.8", "https://8.8.8.8"),
            ("https://[2606:4700::1111]", "https://[2606:4700::1111]"),
            ("https://[2606:4700::1111]:1", "https://[2606:4700::1111]:1"),
        ] {
            let agents = parse(&format!("a=\"{address}\""), true)
                .unwrap_or_else(|| panic!("{address} was not read"));
            assert_eq!(
                agents[0].key_url.as_deref(),
                Some(format!("{key_origin}{DIRECTORY_PATH}").as_str()),
                "{address}"
            );
        }
        for address in [
            // A space or a backslash. The header escapes the backslash.
            " https://a.test",
            "https://a.test ",
            "https:\\\\\\\\a.test",
            "https://a.test\\\\",
            // No slashes or no host.
            "https:a.test",
            "https:/a.test",
            "https://",
            "https:///a.test",
            "https://:443",
            // A path other than '/'.
            "https://a.test/.",
            "https://a.test/..",
            "https://a.test/%2e",
            "https://a.test/b/..",
            "https://a.test//",
            // A user part, which may be empty.
            "https://@a.test",
            "https://:@a.test",
            "https://b@a.test",
            // A host that isn't a name or an address.
            "https://.",
            "https://a..b",
            "https://.a",
            "https://a..",
            "https://-a",
            "https://_a",
            "https://a.-b",
            "https://a._b",
            "https://*",
            "https://a%67ent",
            "https://a+b",
            "https://a~b",
            "https://a|b",
            "https://[fe80::1%25eth0]",
            "https://[fe80::1%eth0]",
            "https://[::1",
            "https://[::1]a",
            "https://[v1.a]",
            // A port that isn't a number up to 65535.
            "https://a.test:65536",
            "https://a.test:x",
            "https://a.test:+1",
        ] {
            assert!(
                parse(&format!("a=\"{address}\""), true).is_none(),
                "{address}"
            );
        }
    }

    /// A label of a host has at most 63 characters, for every type of member,
    /// and the whole name has no limit.
    #[test]
    fn a_label_of_a_host_has_at_most_63_characters() {
        for agent_type in [AGENT_TYPE_DIRECTORY, AGENT_TYPE_JWKS_URI, AGENT_TYPE_CIMD] {
            let read = |host: &str| {
                let header = format!("a=\"https://{host}\";type={agent_type}");
                parse(&header, true).is_some()
            };
            let longest = "a".repeat(63);
            assert!(read(&longest), "{agent_type}");
            assert!(read(&[longest.as_str(); 5].join(".")), "{agent_type}");
            assert!(!read(&format!("{longest}a")), "{agent_type}");
            assert!(!read(&format!("b.{longest}a.")), "{agent_type}");
            assert!(!read("-a.test"), "{agent_type}");
        }
    }

    /// An address of keys or of a card holds only what RFC 3986 allows in a
    /// URI, and is fetched as it is given.
    #[test]
    fn an_address_of_keys_or_a_card_holds_only_what_a_uri_holds() {
        for agent_type in [AGENT_TYPE_JWKS_URI, AGENT_TYPE_CIMD] {
            let read = |address: &str| parse(&format!("a=\"{address}\";type={agent_type}"), true);
            for address in [
                "https://a.test/k",
                "https://a.test/k/../%7C?b=%2f&c=:@/?!$'()*+,;=-._~#d/?",
                "https://a.test?b",
            ] {
                let agents = read(address).unwrap_or_else(|| panic!("{address} was not read"));
                assert_eq!(agents[0].key_url.as_deref(), Some(address));
            }
            for address in [
                "https://a.test/b|c",
                "https://a.test/%",
                "https://a.test/%2",
                "https://a.test/?b=%zz",
                "https://a.test/b c",
                "https://a.test/b^",
                "https://a.test/[b]",
                "https://a.test/#b#c",
                "https://a.test/#<",
                "https://b|c@a.test/",
                "https:a.test/k",
            ] {
                assert!(read(address).is_none(), "{address}");
            }
        }
    }

    /// The media type of an inline directory ends where its name does, or is
    /// followed by parameters.
    #[test]
    fn an_inline_directory_states_exactly_the_directory_media_type() {
        for (after, read) in [
            ("", true),
            (";charset=utf-8", true),
            ("x", false),
            (" ", false),
            (" ;charset=utf-8", false),
            ("/x", false),
        ] {
            let header = format!("a=\"data:{DIRECTORY_MEDIA_TYPE}{after},%7B%7D\"");
            let agents = parse(&header, true);
            assert_eq!(agents.is_some(), read, "{header}");
        }
    }
}
