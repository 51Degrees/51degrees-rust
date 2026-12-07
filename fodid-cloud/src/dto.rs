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

//! Mapping the cloud `fodid` JSON object into a [`FodIdDataBase`].
//!
//! The cloud service returns the identifier values under its `fodid` member,
//! each a base64-encoded OWID envelope string, for example
//! `"idprobglobal": "AzUxZC5lcwBzGTMA..."`. When a value cannot be issued the
//! cloud sends JSON `null` with the reason it has none.
//!
//! [`map_fodid_portion`] reads the object through the shared Cloud Aspect
//! Engine processing in [`fiftyone_cloud_request_engine::aspect`]. It writes
//! each identifier string into the bag under its cloud name (lower case,
//! which the case-folding bag still resolves to the canonical `IdProbGlobal`
//! / `IdProbLic` accessors). A null identifier is left out, and the reason
//! [`aspect_values`] gives it is written under the identifier's name with
//! the suffix `nullreason`, so a no-value keeps the cloud's explanation.

use fiftyone_cloud_request_engine::aspect::{aspect_values, AspectValue, NULL_REASON_SUFFIX};
use fiftyone_fodid_core::FodIdDataBase;
use fiftyone_pipeline_core::PropertyValue;
use serde_json::{Map, Value};

/// Build a [`FodIdDataBase`] from the cloud `fodid` JSON object.
///
/// Returns an empty [`FodIdDataBase`] if `fodid` is not a JSON object, which
/// keeps a malformed or unexpected payload from panicking.
#[cfg(test)]
pub(crate) fn map_fodid_object(fodid: &Value) -> FodIdDataBase {
    match fodid.as_object() {
        Some(object) => map_fodid_portion(object),
        None => FodIdDataBase::new(),
    }
}

/// Build a [`FodIdDataBase`] from the `fodid` portion of the cloud
/// response.
///
/// Each identifier string is written into the data's dynamic bag. A null
/// identifier is left absent, and its reason is written under its name with
/// the suffix [`NULL_REASON_SUFFIX`].
pub(crate) fn map_fodid_portion(portion: &Map<String, Value>) -> FodIdDataBase {
    let mut data = FodIdDataBase::new();
    for (name, value) in aspect_values(portion) {
        match value {
            AspectValue::NoValue(reason) => {
                data.insert(format!("{name}{NULL_REASON_SUFFIX}"), reason);
            }
            // The identifiers are base64 strings. A string maps straight
            // through, any other scalar is held as its text, and a list or
            // object is not an identifier and is left out.
            AspectValue::Value(Value::String(s)) => {
                data.insert(name, PropertyValue::String(s.clone()));
            }
            AspectValue::Value(Value::Bool(b)) => {
                data.insert(name, PropertyValue::String(b.to_string()));
            }
            AspectValue::Value(Value::Number(n)) => {
                data.insert(name, PropertyValue::String(n.to_string()));
            }
            AspectValue::Value(_) => {}
        }
    }
    data
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiftyone_fodid_core::FodIdData;
    use fiftyone_pipeline_core::ElementData;

    #[test]
    fn maps_both_identifier_strings() {
        let fodid = serde_json::json!({
            "idprobglobal": "AzUxZC5lcwBzGTMA",
            "idproblic": "bGljZW5jZQ"
        });
        let data = map_fodid_object(&fodid);
        assert_eq!(data.id_prob_global().value().unwrap(), "AzUxZC5lcwBzGTMA");
        assert_eq!(data.id_prob_lic().value().unwrap(), "bGljZW5jZQ");
    }

    #[test]
    fn null_identifier_is_absent_and_reason_preserved() {
        let fodid = serde_json::json!({
            "idprobglobal": null,
            "idprobglobalnullreason": "The usage policy does not permit a global identifier."
        });
        let data = map_fodid_object(&fodid);

        assert!(!data.id_prob_global().has_value());
        assert_eq!(
            data.get("idprobglobalnullreason").unwrap().as_str(),
            Some("The usage policy does not permit a global identifier.")
        );
    }

    #[test]
    fn non_object_payload_yields_empty_data() {
        let data = map_fodid_object(&serde_json::json!("not an object"));
        assert!(data.keys().is_empty());
    }

    #[test]
    fn structural_values_are_skipped() {
        let fodid = serde_json::json!({ "idprobglobal": ["unexpected", "array"] });
        let data = map_fodid_object(&fodid);
        assert!(!data.id_prob_global().has_value());
    }
}
