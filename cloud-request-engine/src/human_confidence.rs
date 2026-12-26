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

//! The two Human Confidence Properties a sealed result gives, read with
//! [`human_confidence`] from the flow data whose json call redeemed it.
//!
//! The rules are those of
//! [Human Confidence](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#when-humanconfidence-arrives-sealed).

use fiftyone_pipeline_core::{Evidence, FlowData};
use fiftyone_pipeline_engines::AspectPropertyValue;

use crate::CloudRequestEngine;

/// The evidence a page's sealed result arrives in.
pub const SEALED_RESULT_EVIDENCE: &str = "query.humanconfidence";

/// The sealed result a request carries, from [`SEALED_RESULT_EVIDENCE`], or
/// `None` where the evidence is missing or [`is_blank`].
pub(crate) fn sealed_result(evidence: &Evidence) -> Option<&str> {
    evidence
        .get(SEALED_RESULT_EVIDENCE)
        .filter(|value| !is_blank(value))
}

/// Whether `value` is empty or only white space, as .NET's
/// `String.IsNullOrWhiteSpace` decides, which is how the cloud service
/// decides that a call carries no sealed result. Such a value is not one.
pub(crate) fn is_blank(value: &str) -> bool {
    value.chars().all(is_white_space)
}

/// Whether .NET's `Char.IsWhiteSpace` counts `c` as white space: U+0009 to
/// U+000D, U+0020, U+0085, U+00A0, and the Unicode categories Zs, Zl and Zp.
/// Written out rather than taken from [`char::is_whitespace`], so it stays
/// the cloud service's test whatever Unicode version either side moves to.
fn is_white_space(c: char) -> bool {
    matches!(
        c,
        '\u{0009}'..='\u{000D}'
            | '\u{0020}'
            | '\u{0085}'
            | '\u{00A0}'
            | '\u{1680}'
            | '\u{2000}'..='\u{200A}'
            | '\u{2028}'
            | '\u{2029}'
            | '\u{202F}'
            | '\u{205F}'
            | '\u{3000}'
    )
}

/// Why HumanConfidenceSource has no value where nothing in the Pipeline
/// redeems the sealed result: the Pipeline has no Cloud Request Engine, or
/// the flow data holds no answer from the one it has, as for an element
/// that reads the sealed result before the engine runs.
pub(crate) const NOTHING_REDEEMS: &str = "No value: nothing in the Pipeline redeems the sealed \
                                          result. Add a Cloud Request Engine with a License Key \
                                          valid for Human Confidence, as the package \
                                          documentation shows.";

/// Why HumanConfidenceSource has no value where the Cloud Request Engine has
/// no License Key.
pub(crate) const NO_LICENSE_KEY: &str = "No value: the Cloud Request Engine has no License Key. \
                                         Give it a License Key valid for Human Confidence.";

/// Why HumanConfidenceSource has no value where no transaction was kept for
/// the page.
pub(crate) const NO_TRANSACTION: &str = "No value: no transaction is kept for this page. Send \
                                         the sealed result once, with its page id, to the \
                                         server that served the page.";

/// Why HumanConfidenceSource has no value where the engine's recovery
/// period held the request back, and only then.
pub(crate) const NO_REQUEST: &str = "No value: the Cloud Request Engine made no request, \
                                     because it is in a recovery period. Try again later.";

/// Why HumanConfidenceSource has no value where the request failed or timed
/// out, including a discovery request made before it, or where processing
/// could not make it, as for an engine with only an asynchronous client
/// whose fetch was not awaited.
pub(crate) const REQUEST_FAILED: &str = "No value: the request to the remote server failed or \
                                         timed out. Check the connection to the remote server \
                                         and try again.";

/// Why HumanConfidenceSource has no value where the response's errors say
/// the License Key does not cover HumanConfidence.
pub(crate) const NOT_COVERED: &str = "No value: the License Key does not cover HumanConfidence. \
                                      Use a License Key valid for Human Confidence.";

/// Why HumanConfidenceSource has no value where the response has no
/// `derived` member, or one that holds no humanconfidence.
pub(crate) const NO_HUMAN_CONFIDENCE: &str = "No value: the remote server returned no \
                                              HumanConfidence. Check that the cloud endpoint \
                                              supports Human Confidence.";

/// Why HumanConfidenceSource has no value where the response's
/// humanconfidence is null or anything other than `High`, `Medium` or `Low`.
pub(crate) const UNKNOWN_HUMAN_CONFIDENCE: &str = "No value: the remote server returned a \
                                                   HumanConfidence this package does not know. \
                                                   Update the package.";

/// Why HumanConfidenceSource has no value where the response's
/// humanconfidencesource is anything other than `Passive` or `Active`, and
/// the response gives no null reason for it.
pub(crate) const NO_SOURCE: &str = "No value: the remote server returned a \
                                    HumanConfidenceSource this package does not know. Update \
                                    the package.";

/// The member of `derived` the Value is read from.
const HUMAN_CONFIDENCE_MEMBER: &str = "humanconfidence";

/// The member of `derived` the source is read from.
const HUMAN_CONFIDENCE_SOURCE_MEMBER: &str = "humanconfidencesource";

/// The two Properties from a json call that sent a sealed result, as
/// [Redeeming through the JSON call](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#redeeming-through-the-json-call)
/// reads them.
///
/// Redeemed where `derived.humanconfidence` is exactly `High`, `Medium` or
/// `Low` and `derived.humanconfidencesource` exactly `Passive` or `Active`.
/// Otherwise `Medium`, and HumanConfidenceSource has no value: with the
/// remote server's null reason where the response gives one for the
/// source, and with the package's own message where it does not.
pub(crate) fn from_response(json: &str) -> SealedHumanConfidence {
    let root = serde_json::from_str::<serde_json::Value>(json).ok();
    let Some(derived) = root
        .as_ref()
        .and_then(|root| root.get(crate::derived::DERIVED_ELEMENT_DATA_KEY))
        .and_then(serde_json::Value::as_object)
    else {
        return SealedHumanConfidence::not_redeemed(NO_HUMAN_CONFIDENCE);
    };
    let Some(word) = derived.get(HUMAN_CONFIDENCE_MEMBER) else {
        return SealedHumanConfidence::not_redeemed(NO_HUMAN_CONFIDENCE);
    };
    let Some(value) = HumanConfidence::from_response(word.as_str()) else {
        return SealedHumanConfidence::not_redeemed(UNKNOWN_HUMAN_CONFIDENCE);
    };
    let source = derived.get(HUMAN_CONFIDENCE_SOURCE_MEMBER);
    match source.and_then(serde_json::Value::as_str) {
        Some("Passive") => SealedHumanConfidence::redeemed(value, HumanConfidenceSource::Passive),
        Some("Active") => SealedHumanConfidence::redeemed(value, HumanConfidenceSource::Active),
        Some(_) => SealedHumanConfidence::not_redeemed(NO_SOURCE),
        // Null or absent: the remote server's null reason, read as for any
        // other Property, where it gives one.
        None if source.is_none_or(serde_json::Value::is_null) => {
            match crate::aspect::given_null_reason(derived, HUMAN_CONFIDENCE_SOURCE_MEMBER) {
                Some(reason) => SealedHumanConfidence::not_redeemed(reason),
                None => SealedHumanConfidence::not_redeemed(NO_SOURCE),
            }
        }
        None => SealedHumanConfidence::not_redeemed(NO_SOURCE),
    }
}

/// Whether any entry in a response's `errors` list says HumanConfidence is
/// not covered, being any entry that names it.
pub(crate) fn errors_name_human_confidence(errors: &[String]) -> bool {
    errors
        .iter()
        .any(|error| error.to_ascii_lowercase().contains("humanconfidence"))
}

/// The two Properties for a flow data that carries a sealed result in
/// [`SEALED_RESULT_EVIDENCE`], or whose Cloud Request Engine took one from the
/// web request, or `None` where there is neither, because then nothing here
/// changes what the Pipeline gives. The engine takes values from the web
/// request only where it was built without the list of accepted evidence keys
/// and has fetched the list since. While it has no list, only the evidence is
/// read.
///
/// The cloud request engine redeems the sealed result in the flow data's
/// one json call, so every read gives the same Properties and makes no
/// request. Where it redeemed they are the response's Value and source.
/// Where it did not, they are `Medium` and no source, with a message that
/// says which case applied, as
/// [Where the sealed result is not redeemed](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#where-the-sealed-result-is-not-redeemed)
/// lists them. A read never fails and adds no error to the flow data. A
/// failed request is recorded once, as the engine's own error.
pub fn human_confidence(data: &FlowData) -> Option<SealedHumanConfidence> {
    // Read first, because the engine can take the sealed result from the web
    // request rather than the evidence. It keeps these only for a request
    // that carries one.
    if let Some(sealed) = data
        .get(CloudRequestEngine::DATA_KEY)
        .and_then(|cloud| cloud.human_confidence())
    {
        return Some(sealed);
    }
    sealed_result(data.evidence())?;
    // No Cloud Request Engine, or none whose answer is in the flow data yet,
    // so nothing redeemed it.
    Some(SealedHumanConfidence::not_redeemed(NOTHING_REDEEMS))
}

/// Whether the Pipeline processing `data` holds a Cloud Request Engine.
pub(crate) fn has_request_engine(data: &FlowData) -> bool {
    data.pipeline()
        .flow_elements()
        .iter()
        .any(|element| element.data_key() == crate::constants::ELEMENT_DATA_KEY)
}

/// The Requested Properties a redemption names, so the response carries
/// the Value and its source.
pub(crate) const PROPERTIES: [&str; 2] =
    ["derived.HumanConfidence", "derived.HumanConfidenceSource"];

/// The form field the sealed result is sent in.
pub(crate) const SEALED_RESULT_FIELD: &str = "humanconfidence";

/// The form field the transaction is sent in.
pub(crate) const TRANSACTION_FIELD: &str = "transaction";

/// How confident the remote server is that a person is using the browser,
/// the `HumanConfidence` Property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanConfidence {
    /// High confidence.
    High,
    /// Medium confidence.
    Medium,
    /// Low confidence.
    Low,
}

impl HumanConfidence {
    /// The word for this Value, `High`, `Medium` or `Low`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::High => "High",
            Self::Medium => "Medium",
            Self::Low => "Low",
        }
    }

    /// The Value a response's `derived.humanconfidence` holds, or `None` for
    /// anything other than exactly `High`, `Medium` or `Low`.
    pub(crate) fn from_response(word: Option<&str>) -> Option<Self> {
        match word? {
            "High" => Some(Self::High),
            "Medium" => Some(Self::Medium),
            "Low" => Some(Self::Low),
            _ => None,
        }
    }
}

/// How [`HumanConfidence`] was worked out, the `HumanConfidenceSource`
/// Property.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanConfidenceSource {
    /// From the request alone.
    Passive,
    /// The browser also ran the 51Degrees browser tests.
    Active,
}

impl HumanConfidenceSource {
    /// The word for this source, `Passive` or `Active`.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Passive => "Passive",
            Self::Active => "Active",
        }
    }
}

/// The two Properties for a request that carries a sealed Human Confidence
/// result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SealedHumanConfidence {
    value: HumanConfidence,
    source: AspectPropertyValue<HumanConfidenceSource>,
}

impl SealedHumanConfidence {
    /// The Properties of a sealed result that redeemed to `value`, with the
    /// source the response gave.
    pub(crate) fn redeemed(value: HumanConfidence, source: HumanConfidenceSource) -> Self {
        Self {
            value,
            source: AspectPropertyValue::new(source),
        }
    }

    /// The Properties of a sealed result that was not redeemed: `Medium`,
    /// and no source, with `message` saying why.
    pub(crate) fn not_redeemed(message: impl Into<String>) -> Self {
        Self {
            value: HumanConfidence::Medium,
            source: AspectPropertyValue::no_value(message),
        }
    }

    /// The `HumanConfidence` Property: the Value the sealed result redeemed
    /// to, or [`HumanConfidence::Medium`] where it was not redeemed.
    pub fn human_confidence(&self) -> HumanConfidence {
        self.value
    }

    /// The `HumanConfidenceSource` Property: `Passive` or `Active` as the
    /// response gave it where the sealed result redeemed, and otherwise no
    /// value, with the message that says why.
    pub fn human_confidence_source(&self) -> &AspectPropertyValue<HumanConfidenceSource> {
        &self.source
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blank_is_dotnets_is_null_or_white_space() {
        for blank in [
            "", " ", "\t ", "\r\n", "\u{0085}", "\u{00A0}", "\u{1680}", "\u{3000}",
        ] {
            assert!(is_blank(blank), "{blank:?}");
        }
        // Not white space to .NET, whatever their look.
        for value in ["x", "\u{180E}", "\u{200B}", "\u{FEFF}", " x "] {
            assert!(!is_blank(value), "{value:?}");
        }
    }

    #[test]
    fn white_space_is_the_same_set_as_dotnets_for_every_character() {
        // .NET's set is the Unicode White_Space property for every character
        // today, which is what char::is_whitespace reads.
        for c in (0..=0x10FFFF).filter_map(char::from_u32) {
            assert_eq!(is_white_space(c), c.is_whitespace(), "U+{:04X}", c as u32);
        }
    }
}
