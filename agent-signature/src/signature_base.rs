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

//! Rebuilds the signature base, the exact text an agent signed, as RFC 9421
//! section 2.5 sets out.

use std::collections::HashSet;

use crate::scheme::{HTTP, HTTPS};
use crate::structured_field::{serialize_item, Item};

/// The name of the last line of every signature base.
const SIGNATURE_PARAMS_NAME: &str = "@signature-params";

/// The longest signature base, in bytes, the element builds. Each covered
/// component puts the value it names on a line of its own, and identifiers
/// made distinct by their parameters can name the same header many times. A
/// signature whose base would be longer is not checked.
pub(crate) const MAXIMUM_SIGNATURE_BASE_BYTES: usize = 64 * 1024;

/// Why no signature base was built.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum BaseFailure {
    /// A component is not a string, is listed twice, or cannot be rebuilt.
    Unavailable,
    /// The base would hold more than `MAXIMUM_SIGNATURE_BASE_BYTES`.
    TooLarge,
}

/// Finds the value of one covered component.
pub(crate) trait ComponentResolver {
    /// The value of the component named `name`, or `None` where it cannot be
    /// rebuilt.
    fn resolve(&self, name: &str, component: &Item) -> Option<String>;
}

/// The text a component identifier is compared in.
/// See <https://www.rfc-editor.org/rfc/rfc9421#section-2>
fn comparison_form(component: &Item) -> String {
    let mut sorted = component.clone();
    sorted.parameters.sort_by(|(a, _), (b, _)| a.cmp(b));
    serialize_item(&sorted)
}

/// Whether a list of covered components names one component identifier more
/// than once, which RFC 9421 section 2.1 forbids, saying "each component
/// identifier MUST occur only once". Identifiers are compared in their
/// [`comparison_form`], so two spellings of one identifier are the same
/// identifier, and identifiers whose parameters differ are not. One that is
/// not a string is compared in the same way.
/// See <https://www.rfc-editor.org/rfc/rfc9421#section-2.1>
pub(crate) fn repeats_an_identifier(components: &[Item]) -> bool {
    let mut seen = HashSet::new();
    components
        .iter()
        .any(|component| !seen.insert(comparison_form(component)))
}

/// Build the signature base: one line for each covered component in the
/// order the signer listed them, then the `@signature-params` line. The
/// components are taken in that order, and the first that can't be rebuilt, or
/// that takes the length past `MAXIMUM_SIGNATURE_BASE_BYTES`, stops the
/// signature. A component's value is found before the length is compared, and
/// nothing is built until every value is found.
pub(crate) fn build_signature_base(
    components: &[Item],
    signature_params: &str,
    resolver: &dyn ComponentResolver,
) -> Result<String, BaseFailure> {
    let params_line = format!("\"{SIGNATURE_PARAMS_NAME}\": {signature_params}");
    let mut size = params_line.len();
    let mut seen = HashSet::new();
    let mut lines = Vec::with_capacity(components.len());
    for component in components {
        // RFC 9421 section 2.1 requires every component identifier to be a
        // string.
        let name = component.as_string().ok_or(BaseFailure::Unavailable)?;
        if !seen.insert(comparison_form(component)) {
            return Err(BaseFailure::Unavailable);
        }
        // Each identifier is written in its strict serialisation, which is
        // how a compliant signer wrote it whatever spelling the header used.
        let identifier = serialize_item(component);
        // RFC 9421 section 2.5 has the base be ASCII, so a component whose
        // value holds any other character can't be rebuilt.
        let value = resolver
            .resolve(name, component)
            .filter(|value| value.is_ascii())
            .ok_or(BaseFailure::Unavailable)?;
        size += identifier.len() + ": ".len() + value.len() + "\n".len();
        if size > MAXIMUM_SIGNATURE_BASE_BYTES {
            return Err(BaseFailure::TooLarge);
        }
        lines.push((identifier, value));
    }
    if size > MAXIMUM_SIGNATURE_BASE_BYTES {
        return Err(BaseFailure::TooLarge);
    }
    let mut text = String::with_capacity(size);
    for (identifier, value) in &lines {
        text.push_str(identifier);
        text.push_str(": ");
        text.push_str(value);
        text.push('\n');
    }
    text.push_str(&params_line);
    Ok(text)
}

/// Whether the component carries `sf`, `bs`, or `tr`. The strict and byte
/// sequence forms and a trailer need the value written again, which this
/// element does not do for any component, derived or not, and whatever its
/// other parameters are.
pub(crate) fn needs_another_form(component: &Item) -> bool {
    ["sf", "bs", "tr"]
        .iter()
        .any(|flag| component.parameter(flag).is_some())
}

/// The value without the white space around it, which RFC 9110 section 5.6.3
/// defines as spaces and tabs. Any other character is part of the value.
pub(crate) fn trim_white_space(value: &str) -> &str {
    value.trim_matches([' ', '\t'])
}

/// The `@authority` value RFC 9421 section 2.2.3 describes: the host
/// lowercased, with the port removed where it is empty or the default one for
/// the scheme, as RFC 3986 section 6.2.3 and RFC 9110 section 4.2.3 write it.
/// Port 80 or 443 gives no authority where the scheme is not known, because
/// it stays in one scheme and not in the other.
/// A host in square brackets keeps them, and only a port after the closing
/// bracket is removed. A host with no name before its first colon gives no
/// authority.
pub(crate) fn build_authority(host: &str, scheme: Option<&str>) -> Option<String> {
    let authority = trim_white_space(host).to_ascii_lowercase();
    if authority.is_empty() || authority.starts_with(':') {
        return None;
    }
    let search_from = authority.rfind(']').unwrap_or(0);
    let separator = authority[search_from..]
        .find(':')
        .map(|index| index + search_from);
    let Some(index) = separator else {
        return Some(authority);
    };
    let removed = match (&authority[index..], scheme) {
        (":", _) => true,
        (":80" | ":443", None) => return None,
        (port, Some(HTTP)) => port == ":80",
        (port, Some(HTTPS)) => port == ":443",
        _ => false,
    };
    Some(if removed {
        authority[..index].to_owned()
    } else {
        authority
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::structured_field::{parse_dictionary, Member};

    /// Gives every component the same value, so only the checks of the
    /// components themselves decide whether a base is built.
    struct AnyValue;

    impl ComponentResolver for AnyValue {
        fn resolve(&self, _name: &str, _component: &Item) -> Option<String> {
            Some(String::from("value"))
        }
    }

    /// The covered components of a `Signature-Input` member written `list`.
    fn components(list: &str) -> Vec<Item> {
        let input = parse_dictionary(&format!("sig={list}")).expect(list);
        match input.get("sig") {
            Some(Member::InnerList(items, _)) => items.clone(),
            other => panic!("{list} is not an inner list: {other:?}"),
        }
    }

    /// Whether a base is built for the components written `list`.
    fn builds(list: &str) -> bool {
        build_signature_base(&components(list), "params", &AnyValue).is_ok()
    }

    /// A covered component that is not a string makes the signature
    /// unverifiable, as the Agent Signature Element specification says.
    #[test]
    fn a_component_that_is_not_a_string_gives_no_base() {
        assert!(builds(r#"("@method" "@authority")"#));
        for list in [
            r#"("@method" 1)"#,
            r#"("@method" method)"#,
            r#"("@method" ?1)"#,
        ] {
            assert!(!builds(list), "{list}");
        }
    }

    /// A component listed twice makes the signature unverifiable, as the
    /// Agent Signature Element specification says, and the same component
    /// with other parameters is another component.
    #[test]
    fn a_component_listed_twice_gives_no_base() {
        for list in [
            r#"("@method" "@method")"#,
            r#"("content-type" "@method" "content-type")"#,
            r#"("@query-param";name="a" "@query-param";name="a")"#,
        ] {
            assert!(!builds(list), "{list}");
        }
        assert!(builds(
            r#"("@query-param";name="a" "@query-param";name="b")"#
        ));
    }

    /// RFC 9421 section 2.1 has each component identifier occur only once.
    /// Two spellings of one identifier repeat it, and the same name with
    /// other parameters doesn't.
    #[test]
    fn a_repeated_identifier_is_found() {
        for list in [
            r#"("@authority" "@authority")"#,
            r#"("content-type" "@method" "content-type")"#,
            r#"("@query-param";name="a" "@query-param";name="a")"#,
            r#"("@method" 1 1)"#,
            r#"(a "a" a)"#,
        ] {
            assert!(repeats_an_identifier(&components(list)), "{list}");
        }
        for list in [
            r#"("@authority" "@method")"#,
            r#"("@query-param";name="a" "@query-param";name="b")"#,
            r#"("@method" 1 2)"#,
            r#"(a "a")"#,
        ] {
            assert!(!repeats_an_identifier(&components(list)), "{list}");
        }
    }

    /// Gives one value of a set length for every component.
    struct LongValue(usize);

    impl ComponentResolver for LongValue {
        fn resolve(&self, _name: &str, _component: &Item) -> Option<String> {
            Some("v".repeat(self.0))
        }
    }

    /// A base of exactly 64 KB is built, and one byte more is not.
    #[test]
    fn a_base_over_64_kb_is_not_built() {
        let around = r#""a": "#.len() + "\n".len() + r#""@signature-params": params"#.len();
        let fits = MAXIMUM_SIGNATURE_BASE_BYTES - around;
        let base = build_signature_base(&components(r#"("a")"#), "params", &LongValue(fits));
        assert_eq!(
            base.map(|text| text.len()),
            Ok(MAXIMUM_SIGNATURE_BASE_BYTES)
        );
        assert_eq!(
            build_signature_base(&components(r#"("a")"#), "params", &LongValue(fits + 1)),
            Err(BaseFailure::TooLarge)
        );
        assert_eq!(MAXIMUM_SIGNATURE_BASE_BYTES, 65_536);
    }

    /// Has a value only for the component `a`, of the length given.
    struct OnlyA(usize);

    impl ComponentResolver for OnlyA {
        fn resolve(&self, name: &str, _component: &Item) -> Option<String> {
            (name == "a").then(|| "v".repeat(self.0))
        }
    }

    /// The components are taken in order. The first that can't be rebuilt
    /// decides, even where the parameters alone pass the limit, and one that
    /// passes the limit decides before those after it.
    #[test]
    fn the_first_component_that_stops_the_base_decides() {
        let long = "p".repeat(MAXIMUM_SIGNATURE_BASE_BYTES);
        let over = MAXIMUM_SIGNATURE_BASE_BYTES;
        for (list, params, length, expected) in [
            (r#"("b")"#, long.as_str(), 1, BaseFailure::Unavailable),
            (r#"("a")"#, long.as_str(), 1, BaseFailure::TooLarge),
            (r#"("a" "b")"#, long.as_str(), 1, BaseFailure::TooLarge),
            (r#"()"#, long.as_str(), 1, BaseFailure::TooLarge),
            (r#"("a" "b")"#, "params", over, BaseFailure::TooLarge),
            (r#"("b" "a")"#, "params", over, BaseFailure::Unavailable),
            (r#"("a" 1)"#, "params", over, BaseFailure::TooLarge),
            (r#"(1 "a")"#, "params", over, BaseFailure::Unavailable),
        ] {
            assert_eq!(
                build_signature_base(&components(list), params, &OnlyA(length)),
                Err(expected),
                "{list} with {} bytes of parameters",
                params.len()
            );
        }
    }

    #[test]
    fn a_default_port_is_removed_from_the_authority() {
        assert_eq!(
            build_authority("Example.COM:443", Some("https")).as_deref(),
            Some("example.com")
        );
        assert_eq!(
            build_authority("example.com:80", Some("http")).as_deref(),
            Some("example.com")
        );
        assert_eq!(
            build_authority("example.com:8443", Some("https")).as_deref(),
            Some("example.com:8443")
        );
        assert_eq!(
            build_authority("example.com:80", Some("https")).as_deref(),
            Some("example.com:80")
        );
        assert_eq!(
            build_authority("[2001:db8::1]:443", Some("https")).as_deref(),
            Some("[2001:db8::1]")
        );
        // Where the scheme is not known, neither port can be told from the
        // default one.
        for host in ["[2001:db8::1]:443", "example.com:443", "example.com:80"] {
            assert_eq!(build_authority(host, None), None, "{host}");
        }
        assert_eq!(
            build_authority("[2001:db8::1]", None).as_deref(),
            Some("[2001:db8::1]")
        );
        assert_eq!(build_authority("", None), None);
    }

    /// RFC 3986 section 6.2.3 has an empty port be left out with its colon.
    #[test]
    fn an_empty_port_is_removed_from_the_authority() {
        for scheme in [None, Some("http"), Some("https")] {
            for (host, expected) in [
                ("Example.COM:", Some("example.com")),
                ("[::1]:", Some("[::1]")),
                ("example.com: ", Some("example.com")),
                ("example.com:\t", Some("example.com")),
                // The rows from here on hold with or without that rule. A
                // port is only what follows the first colon.
                ("example.com::", Some("example.com::")),
                ("a:b:", Some("a:b:")),
                ("2001:db8::", Some("2001:db8::")),
                ("[::1]", Some("[::1]")),
                ("example.com:8080", Some("example.com:8080")),
                (":", None),
                (":443", None),
            ] {
                assert_eq!(
                    build_authority(host, scheme).as_deref(),
                    expected,
                    "{host} {scheme:?}"
                );
            }
        }
    }

    /// RFC 9421 section 2.5 has the base be ASCII, so a component whose value
    /// isn't can't be rebuilt.
    #[test]
    fn a_value_outside_ascii_gives_no_base() {
        struct Accented;
        impl ComponentResolver for Accented {
            fn resolve(&self, _name: &str, _component: &Item) -> Option<String> {
                Some("caf\u{e9}".to_owned())
            }
        }
        assert_eq!(
            build_signature_base(&components(r#"("a")"#), "params", &Accented),
            Err(BaseFailure::Unavailable)
        );
    }
}
