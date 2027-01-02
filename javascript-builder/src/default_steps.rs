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

//! The default of each step in
//! [`JavaScriptBuilderSteps`](crate::JavaScriptBuilderSteps).
//!
//! A caller's step can call the function of the same name here to keep the
//! default for part of its work.

use fiftyone_cloud_request_engine::{PAGE_EVIDENCE, SEALED_RESULT_EVIDENCE};
use fiftyone_pipeline_core::constants::{
    EVIDENCE_NEVER_PASSED_ON, EVIDENCE_QUERY_PREFIX, EVIDENCE_SEPARATOR,
};
use fiftyone_pipeline_engines_fiftyone::constants::{EVIDENCE_SEQUENCE, EVIDENCE_SESSIONID};
use fiftyone_pipeline_engines_fiftyone::SequenceElement;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};

use crate::steps::JavaScriptBuilderContext;
use crate::template_data::{safe_sequence, safe_session_id};

/// The characters [`url_encode`] percent-encodes. Letters, digits,
/// `- _ . ! * ( )` and the space are left out, as .NET's
/// `WebUtility.UrlEncode` leaves them, and the space is then written as `+`.
const URL_ENCODE_SET: &AsciiSet = &NON_ALPHANUMERIC
    .remove(b'-')
    .remove(b'_')
    .remove(b'.')
    .remove(b'!')
    .remove(b'*')
    .remove(b'(')
    .remove(b')')
    .remove(b' ');

/// Encode a parameter name or value as .NET's `WebUtility.UrlEncode` does.
/// A space becomes `+`, and every byte of the UTF-8 text other than a letter,
/// a digit or one of `- _ . ! * ( )` becomes `%` and two upper case hex
/// digits.
fn url_encode(text: &str) -> String {
    utf8_percent_encode(text, URL_ENCODE_SET)
        .to_string()
        .replace(' ', "+")
}

/// Every `query.` evidence value whose key an element in the pipeline accepts,
/// as [Process](https://github.com/51Degrees/specifications/blob/4f84037bbbeaa2253681e3f3c0b913b42c244755/pipeline-specification/pipeline-elements/javascript-builder.md#process)
/// says, apart from the session id and sequence, the keys in
/// [`EVIDENCE_NEVER_PASSED_ON`], and apart from a sealed Human
/// Confidence result and the page id sent with it, which a package never puts
/// into the JavaScript Builder's output, as
/// [What a package never exposes](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#what-a-package-never-exposes)
/// says. Each is named by the text after `query.` in the key as it was
/// given, with the name and value encoded as .NET's `WebUtility.UrlEncode`
/// encodes them, in the order the evidence was added, as .NET gives them.
pub fn get_parameters(context: &JavaScriptBuilderContext<'_>) -> Vec<(String, String)> {
    let query_prefix = format!("{EVIDENCE_QUERY_PREFIX}{EVIDENCE_SEPARATOR}");
    let accepted = context.data().evidence_key_filter();
    let mut parameters = Vec::new();

    for entry in context.data().evidence().entries() {
        // Evidence keys are lowercased, and so are the excluded keys.
        let key = entry.key();
        if !key.starts_with(&query_prefix)
            || !accepted.include(key)
            || EVIDENCE_NEVER_PASSED_ON.contains(&key)
            || key.eq_ignore_ascii_case(EVIDENCE_SESSIONID)
            || key.eq_ignore_ascii_case(EVIDENCE_SEQUENCE)
            || key.eq_ignore_ascii_case(SEALED_RESULT_EVIDENCE)
            || key.eq_ignore_ascii_case(PAGE_EVIDENCE)
        {
            continue;
        }
        // The key as given starts with `query.` in some case, so the text
        // after it is the field as given. The lowercase field is the fallback
        // should that not fall on a character boundary.
        let field = entry
            .key_as_given()
            .get(query_prefix.len()..)
            .unwrap_or(&key[query_prefix.len()..]);
        parameters.push((url_encode(field), url_encode(entry.value())));
    }

    parameters
}

/// The sequence from the Sequence element's data, which has already added
/// one to any `query.sequence` evidence. `1` when no Sequence element ran,
/// it could not read the request's sequence, or its sequence is not
/// positive.
///
/// The specification says a pipeline with no Sequence element renders the
/// sequence as `1`, so the `query.sequence` evidence is never read here.
pub fn get_sequence(context: &JavaScriptBuilderContext<'_>) -> i32 {
    let sequence = context
        .data()
        .get(SequenceElement::KEY)
        .and_then(|sequence| sequence.sequence())
        .and_then(|sequence| i32::try_from(sequence).ok())
        .unwrap_or(1);
    safe_sequence(sequence)
}

/// The session id from the Sequence element's data. An empty string when no
/// Sequence element ran or its session id is not 1 to 64 ASCII letters,
/// digits and hyphens.
///
/// The specification says a pipeline with no Sequence element renders an
/// empty session id, so the `query.session-id` evidence is never read here.
pub fn get_session_id(context: &JavaScriptBuilderContext<'_>) -> String {
    let session_id = context
        .data()
        .get(SequenceElement::KEY)
        .and_then(|sequence| sequence.session_id())
        .unwrap_or("");
    safe_session_id(session_id.to_owned())
}

/// True when the pipeline has an element whose data key is `fodid`, ignoring
/// case, offering at least one available property, as .NET decides.
///
/// A builder given
/// [`set_user_prompt`](crate::JavaScriptBuilderElementBuilder::set_user_prompt)
/// gives that answer instead. A builder given a cloud request engine, through
/// [`set_shared_cloud_request_engine`](crate::JavaScriptBuilderElementBuilder::set_shared_cloud_request_engine)
/// or
/// [`set_cloud_request_engine`](crate::JavaScriptBuilderElementBuilder::set_cloud_request_engine),
/// gives true when the engine's licensed products include 51Did, and false
/// while the shared engine's discovery has not completed.
pub fn render_user_prompt(context: &JavaScriptBuilderContext<'_>) -> bool {
    context.element().user_prompt(context.data())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::element::JavaScriptBuilderElement;
    use fiftyone_pipeline_core::{
        Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
        PropertyMetaData, Result,
    };
    use std::sync::Arc;

    /// An element that accepts the keys its filter includes, and does nothing.
    struct Accepting<F>(F);

    impl<F: EvidenceKeyFilter + 'static> FlowElement for Accepting<F> {
        fn process(&self, _data: &mut FlowData) -> Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "accepting"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.0
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }

    /// Accepts every key.
    struct EveryKey;

    impl EvidenceKeyFilter for EveryKey {
        fn include(&self, _key: &str) -> bool {
            true
        }
    }

    /// Build a flow data carrying the supplied evidence on a pipeline of the
    /// JavaScript builder and an element that accepts every key, without
    /// processing it.
    fn flow_data_with(pairs: &[(&str, &str)]) -> FlowData {
        flow_data_accepting(EveryKey, pairs)
    }

    /// Build a flow data as [`flow_data_with`] does, where the other element
    /// accepts the keys the filter includes.
    fn flow_data_accepting(
        filter: impl EvidenceKeyFilter + 'static,
        pairs: &[(&str, &str)],
    ) -> FlowData {
        let mut builder = Evidence::builder();
        for (key, value) in pairs {
            builder = builder.add(*key, *value);
        }
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(Accepting(filter)))
            .add_element(Arc::new(JavaScriptBuilderElement::new()))
            .build()
            .expect("pipeline builds");
        pipeline.create_flow_data_with(builder.build())
    }

    /// Build a flow data carrying the supplied evidence and process it on a
    /// pipeline whose only element is the Sequence element, so the Sequence
    /// element's data is there to read.
    fn flow_data_after_sequence(pairs: &[(&str, &str)]) -> FlowData {
        let mut builder = Evidence::builder();
        for (key, value) in pairs {
            builder = builder.add(*key, *value);
        }
        let pipeline = Pipeline::builder()
            .add_element(Arc::new(SequenceElement::new()))
            .build()
            .expect("pipeline builds");
        let mut data = pipeline.create_flow_data_with(builder.build());
        data.process().expect("the Sequence element runs");
        data
    }

    /// The default parameters for the supplied evidence.
    fn parameters(pairs: &[(&str, &str)]) -> Vec<(String, String)> {
        let element = JavaScriptBuilderElement::new();
        let data = flow_data_with(pairs);
        get_parameters(&JavaScriptBuilderContext::new(&element, &data))
    }

    /// The value of one parameter, if it is there.
    fn parameter<'a>(parameters: &'a [(String, String)], name: &str) -> Option<&'a str> {
        parameters
            .iter()
            .find(|(n, _)| n == name)
            .map(|(_, value)| value.as_str())
    }

    #[test]
    fn session_id_and_sequence_come_from_the_sequence_element() {
        let element = JavaScriptBuilderElement::new();
        let data =
            flow_data_after_sequence(&[("query.session-id", "abc-123"), ("query.sequence", "7")]);
        let context = JavaScriptBuilderContext::new(&element, &data);
        assert_eq!(get_session_id(&context), "abc-123");
        assert_eq!(get_sequence(&context), 8);
    }

    #[test]
    fn without_a_sequence_element_the_evidence_is_not_read() {
        let element = JavaScriptBuilderElement::new();
        let data = flow_data_with(&[("query.session-id", "abc-123"), ("query.sequence", "7")]);
        let context = JavaScriptBuilderContext::new(&element, &data);
        assert_eq!(get_session_id(&context), "");
        assert_eq!(get_sequence(&context), 1);
    }

    #[test]
    fn session_id_and_sequence_are_safe() {
        let element = JavaScriptBuilderElement::new();
        let data =
            flow_data_after_sequence(&[("query.session-id", "a\"b"), ("query.sequence", "-2")]);
        // The Sequence element keeps the session id as given, which is not
        // safe for the script, and reads -2 as no sequence, giving 1.
        let sequence = data.get(SequenceElement::KEY).expect("sequence data");
        assert_eq!(sequence.session_id(), Some("a\"b"));
        assert_eq!(sequence.sequence(), Some(1));
        let context = JavaScriptBuilderContext::new(&element, &data);
        assert_eq!(get_session_id(&context), "");
        assert_eq!(get_sequence(&context), 1);
    }

    #[test]
    fn without_evidence_the_session_id_is_empty_and_the_sequence_one() {
        let element = JavaScriptBuilderElement::new();
        let data = flow_data_with(&[]);
        let context = JavaScriptBuilderContext::new(&element, &data);
        assert_eq!(get_session_id(&context), "");
        assert_eq!(get_sequence(&context), 1);
    }

    #[test]
    fn parameters_are_the_query_values_the_pipeline_accepts() {
        let element = JavaScriptBuilderElement::new();
        let data = flow_data_accepting(
            EvidenceKeyFilterWhitelist::new(["query.accepted", "query.sequence", "header.x-field"]),
            &[
                ("Query.Accepted", "kept"),
                ("query.field", "left-out"),
                ("query.51D_field", "left-out"),
                ("query.sequence", "3"),
                ("header.x-field", "a-header"),
                ("query.fod-js-object-name", "named"),
            ],
        );
        assert_eq!(
            get_parameters(&JavaScriptBuilderContext::new(&element, &data)),
            [
                ("Accepted".to_owned(), "kept".to_owned()),
                ("fod-js-object-name".to_owned(), "named".to_owned()),
            ]
        );
    }

    /// Eight query keys are left out in any letter case though an element
    /// accepts every key, and a name that only starts or ends like one stays.
    #[test]
    fn parameters_leave_out_the_evidence_never_passed_on() {
        // Every key is checked before the test fails, so it names each one.
        let mut given = Vec::new();
        let element = JavaScriptBuilderElement::new();
        for key in [
            "query.signature",
            "query.signature-input",
            "query.signature-agent",
            "query.host",
            "query.protocol",
            "query.request-method",
            "query.request-path",
            "query.request-query",
        ] {
            for spelling in [key.to_owned(), key.to_uppercase()] {
                given.extend(parameters(&[(&spelling, "value")]));
            }
            let data =
                flow_data_accepting(EvidenceKeyFilterWhitelist::new([key]), &[(key, "value")]);
            let context = JavaScriptBuilderContext::new(&element, &data);
            given.extend(get_parameters(&context));
        }
        assert_eq!(given, []);
        for name in ["hosts", "a.host", "signature-input-2", "request"] {
            let key = format!("query.{name}");
            assert_eq!(
                parameters(&[(&key, "value")]),
                [(name.to_owned(), "value".to_owned())]
            );
        }
    }

    /// Includes one key in one letter case.
    struct OneSpelling(&'static str);

    impl EvidenceKeyFilter for OneSpelling {
        fn include(&self, key: &str) -> bool {
            key == self.0
        }
    }

    /// The filter is asked with the key in lower case, as evidence holds it,
    /// and the parameter has the name as it was given.
    #[test]
    fn a_filter_that_heeds_letter_case_is_asked_in_lower_case() {
        let element = JavaScriptBuilderElement::new();
        for (accepted, expected) in [
            (
                "query.accepted",
                vec![("Accepted".to_owned(), "kept".to_owned())],
            ),
            ("Query.Accepted", Vec::new()),
        ] {
            let data = flow_data_accepting(OneSpelling(accepted), &[("Query.Accepted", "kept")]);
            assert_eq!(
                get_parameters(&JavaScriptBuilderContext::new(&element, &data)),
                expected,
                "{accepted}"
            );
        }
    }

    /// It counts wherever that element is.
    #[test]
    fn a_key_any_element_accepts_is_a_parameter() {
        for place in ["before the builder", "after the builder", "in a group"] {
            let accepting: Arc<dyn FlowElement> =
                Arc::new(Accepting(EvidenceKeyFilterWhitelist::new([
                    "query.accepted",
                ])));
            let builder: Arc<dyn FlowElement> = Arc::new(JavaScriptBuilderElement::new());
            let pipeline = match place {
                "before the builder" => Pipeline::builder()
                    .add_element(accepting)
                    .add_element(builder),
                "after the builder" => Pipeline::builder()
                    .add_element(builder)
                    .add_element(accepting),
                _ => Pipeline::builder().add_parallel_elements([builder, accepting]),
            }
            .build()
            .expect("pipeline builds");
            let data = pipeline.create_flow_data_with(
                Evidence::builder()
                    .add("query.accepted", "kept")
                    .add("query.field", "left-out")
                    .build(),
            );
            let element = JavaScriptBuilderElement::new();
            assert_eq!(
                get_parameters(&JavaScriptBuilderContext::new(&element, &data)),
                [("accepted".to_owned(), "kept".to_owned())],
                "{place}"
            );
        }
    }

    #[test]
    fn parameters_exclude_session_and_sequence() {
        let parameters = parameters(&[
            ("query.session-id", "abc"),
            ("query.sequence", "3"),
            ("query.user-agent", "test agent"),
            ("query.fod-js-object-name", "myObj"),
            ("header.host", "ignored"),
        ]);

        // Session id and sequence are excluded.
        assert_eq!(parameter(&parameters, "session-id"), None);
        assert_eq!(parameter(&parameters, "sequence"), None);
        // header.* evidence is excluded, as only query.* is taken.
        assert!(!parameters.iter().any(|(_, value)| value == "ignored"));
        // The remaining query.* keys are present with the prefix stripped, and
        // the space in the value is encoded as '+', as .NET encodes it.
        assert_eq!(parameter(&parameters, "user-agent"), Some("test+agent"));
        assert_eq!(parameter(&parameters, "fod-js-object-name"), Some("myObj"));
        assert_eq!(parameters.len(), 2);
    }

    #[test]
    fn parameters_leave_out_the_sealed_human_confidence_and_its_page() {
        let parameters = parameters(&[
            ("query.humanconfidence", "a-made-up-sealed-value"),
            ("query.HumanConfidencePage", "a-made-up-page-id"),
            ("query.mark", "kept"),
        ]);
        assert_eq!(
            parameters,
            [("mark".to_owned(), "kept".to_owned())],
            "neither value reaches the script"
        );
    }

    #[test]
    fn parameters_keep_the_evidence_order_and_the_key_as_given() {
        let parameters = parameters(&[
            ("query.Zebra", "1"),
            ("query.session-id", "abc"),
            ("query.apple", "2"),
            ("query.Mango Tree", "3"),
        ]);
        assert_eq!(
            parameters,
            vec![
                ("Zebra".to_owned(), "1".to_owned()),
                ("apple".to_owned(), "2".to_owned()),
                ("Mango+Tree".to_owned(), "3".to_owned()),
            ]
        );
    }

    #[test]
    fn parameter_names_and_values_are_encoded_as_dotnet_encodes_them() {
        // Each pair is the text and what .NET's WebUtility.UrlEncode gives
        // for it.
        for (text, encoded) in [
            ("test agent", "test+agent"),
            ("a+b", "a%2Bb"),
            ("a=b&c", "a%3Db%26c"),
            ("-_.!*()", "-_.!*()"),
            ("~", "%7E"),
            ("'", "%27"),
            ("\"", "%22"),
            ("/?#[]@", "%2F%3F%23%5B%5D%40"),
            ("%", "%25"),
            ("caf\u{e9}", "caf%C3%A9"),
            ("\u{20ac}", "%E2%82%AC"),
            ("\u{1f600}", "%F0%9F%98%80"),
            ("  ", "++"),
            ("", ""),
            ("x<y>z", "x%3Cy%3Ez"),
            ("^`{|}", "%5E%60%7B%7C%7D"),
            ("line\nbreak", "line%0Abreak"),
            ("tab\there", "tab%09here"),
            (",;:$", "%2C%3B%3A%24"),
        ] {
            assert_eq!(url_encode(text), encoded, "{text:?}");
        }

        let parameters = parameters(&[("query.a b", "c d")]);
        assert_eq!(parameter(&parameters, "a+b"), Some("c+d"));
    }

    #[test]
    fn the_user_prompt_is_off_in_a_pipeline_with_no_51did_element() {
        let element = JavaScriptBuilderElement::new();
        let data = flow_data_with(&[]);
        assert!(!render_user_prompt(&JavaScriptBuilderContext::new(
            &element, &data
        )));
    }
}
