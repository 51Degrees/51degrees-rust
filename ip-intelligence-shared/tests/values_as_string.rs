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

//! The stored string of each property, beside the value parsed from it.

use fiftyone_ip_intelligence_shared::{
    IpIntelligenceDataBase, IpIntelligencePropertyReader, IP_DATA_KEY_NAME,
};
use fiftyone_pipeline_core::ElementData;
use fiftyone_pipeline_engines::ProvidesValuesAsString;

/// The stored string of the property, or [`None`] when it has none.
fn text(strings: &dyn ProvidesValuesAsString, name: &str) -> Option<String> {
    strings.value_as_string(name).value().ok().cloned()
}

/// Reads each property as an engine does that parses the strings its data
/// stores: it records the string and sets the parsed value, or no value when
/// the string does not parse.
struct StoredStrings {
    names: Vec<String>,
}

impl StoredStrings {
    fn new() -> Self {
        let names = [
            "latitude",
            "accuracyradius",
            "isproxy",
            "asn",
            "countrycode",
        ];
        StoredStrings {
            names: names.iter().map(|name| name.to_string()).collect(),
        }
    }
}

impl IpIntelligencePropertyReader for StoredStrings {
    fn property_names(&self) -> &[String] {
        &self.names
    }

    fn position(&self, name: &str) -> Option<usize> {
        self.names.iter().position(|held| held == name)
    }

    fn read_property(
        &self,
        position: usize,
        data: &mut IpIntelligenceDataBase,
    ) -> Result<(), String> {
        let name = self.names[position].as_str();
        match name {
            "latitude" => {
                data.set_stored_string(name, "51.4500");
                data.set_float(name, 51.45);
            }
            "accuracyradius" => {
                data.set_stored_string(name, "Unknown");
            }
            "isproxy" => {
                data.set_stored_string(name, "True");
                data.set_boolean(name, true);
            }
            "asn" => {
                data.set_stored_string(name, "AS13335");
                data.set_string(name, "AS13335");
            }
            _ => data.set_string_no_value(name, "no value here"),
        }
        Ok(())
    }
}

fn read_data() -> IpIntelligenceDataBase {
    IpIntelligenceDataBase::new(IP_DATA_KEY_NAME)
        .with_values_as_strings()
        .with_reader(StoredStrings::new())
}

#[test]
fn a_property_gives_the_string_it_was_parsed_from() {
    let data = read_data();
    let strings = data.values_as_string().expect("the data holds strings");
    assert_eq!(text(strings, "Latitude").as_deref(), Some("51.4500"));
    assert_eq!(text(strings, "IsProxy").as_deref(), Some("True"));
    assert_eq!(text(strings, "Asn").as_deref(), Some("AS13335"));
    // The typed accessors still give the parsed values.
    assert_eq!(data.float("Latitude").value().ok().copied(), Some(51.45));
    assert_eq!(data.boolean("IsProxy").value().ok().copied(), Some(true));
    // Any reader of the element data can ask for the string by name.
    assert_eq!(data.stored_string("IsProxy").as_deref(), Some("True"));
    assert_eq!(data.stored_string("CountryCode"), None);
}

#[test]
fn a_string_that_does_not_parse_is_still_given() {
    let data = read_data();
    let strings = data.values_as_string().expect("the data holds strings");
    assert_eq!(text(strings, "AccuracyRadius").as_deref(), Some("Unknown"));
    assert!(data.integer("AccuracyRadius").value().is_err());
}

#[test]
fn a_property_with_no_value_gives_its_reason() {
    let data = read_data();
    let strings = data.values_as_string().expect("the data holds strings");
    let value = strings.value_as_string("CountryCode");
    assert_eq!(value.no_value_message(), Some("no value here"));
    assert!(strings.value_as_string("NotAProperty").value().is_err());
}

#[test]
fn a_value_set_directly_gives_its_string() {
    let mut data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_values_as_strings();
    data.set_string("RegisteredName", "Cloudflare");
    data.set_float("Longitude", -0.97);
    data.set_stored_string("Longitude", "-0.9700");
    let strings = data.values_as_string().expect("the data holds strings");
    assert_eq!(
        text(strings, "RegisteredName").as_deref(),
        Some("Cloudflare")
    );
    assert_eq!(text(strings, "Longitude").as_deref(), Some("-0.9700"));
}

#[test]
fn data_that_does_not_hold_strings_gives_none() {
    let data = IpIntelligenceDataBase::new(IP_DATA_KEY_NAME).with_reader(StoredStrings::new());
    assert!(data.values_as_string().is_none());
}
