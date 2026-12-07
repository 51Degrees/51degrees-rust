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

//! Name the properties an example asks for that the data file or Resource
//! Key in use does not give, and say where to ask about the Enterprise data
//! file or a paid Resource Key.
//!
//! The on-premise examples run on the free data files and also ask for
//! properties only the Enterprise data file has. Each example passes the
//! property names its engine reports for the loaded data file, so a property
//! the file does not carry is told apart from one the file carries but has no
//! value for with the evidence given.
//!
//! The cloud examples run on a free Resource Key and also ask for properties
//! only a paid Resource Key returns. Each passes the property names its cloud
//! engine reports for the key, read with [`element_properties`].

use fiftyone_pipeline_core::Pipeline;

/// Printed in place of a value when the data file in use does not carry the
/// property.
pub const NEEDS_ENTERPRISE_DATA_FILE: &str = "needs the Enterprise data file";

/// Whether `available` holds `name`, ignoring case as property names do.
pub fn is_available(name: &str, available: &[String]) -> bool {
    available
        .iter()
        .any(|property| property.eq_ignore_ascii_case(name))
}

/// The names in `wanted` that `available` does not hold, in `wanted`'s order.
pub fn missing_properties<'a>(wanted: &[&'a str], available: &[String]) -> Vec<&'a str> {
    wanted
        .iter()
        .copied()
        .filter(|name| !is_available(name, available))
        .collect()
}

/// The names in `wanted` that `available` does not hold and that `free` does
/// not name, in `wanted`'s order, matched ignoring case. A cloud example
/// passes the properties it shows as `wanted` and the properties a free
/// Resource Key includes as `free`, so a property that is missing because it
/// needs a paid Resource Key is named, and one that is missing only because it
/// is free is held back.
pub fn missing_paid_properties<'a>(
    wanted: &[&'a str],
    free: &[&str],
    available: &[String],
) -> Vec<&'a str> {
    missing_properties(wanted, available)
        .into_iter()
        .filter(|name| {
            !free
                .iter()
                .any(|allowed| allowed.eq_ignore_ascii_case(name))
        })
        .collect()
}

/// The names of the properties the element whose data key is
/// `element_data_key` in `pipeline` can return, matched ignoring case. For a
/// cloud engine these are the properties the Resource Key returns. `None`
/// when an engine has not read them from the cloud, so an example says
/// nothing about properties it cannot know about.
pub fn element_properties(pipeline: &Pipeline, element_data_key: &str) -> Option<Vec<String>> {
    let elements: Vec<_> = pipeline
        .flow_elements()
        .iter()
        .filter(|element| element.data_key().eq_ignore_ascii_case(element_data_key))
        .collect();
    // Asking whether the properties are loaded is what makes a cloud engine
    // read them, so it comes before reading the list.
    if !elements.iter().all(|element| element.properties_loaded()) {
        return None;
    }
    Some(
        elements
            .iter()
            .flat_map(|element| element.properties().iter())
            .map(|property| property.name.clone())
            .collect(),
    )
}

/// The message an example prints once when the data file in use does not
/// carry some of the properties it asks for. It names them and gives
/// `contact_url`, the example's own link for asking about a copy of the
/// Enterprise data file. `None` when nothing is missing.
pub fn enterprise_data_file_message(missing: &[&str], contact_url: &str) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "The data file in use does not carry {}. {} the Enterprise data \
         file. Contact us about getting a copy at {contact_url}",
        join_names(missing),
        need(missing)
    ))
}

/// The message a Device Detection cloud example prints once when the Resource
/// Key in use does not return some of the properties it asks for. It names
/// them, then, because a Resource Key's properties are chosen when it is
/// created and cannot be changed afterwards, gives `configure_url` to create a
/// new Resource Key that includes them, and `contact_url` to ask about the
/// paid License Key a paid Resource Key needs. `None` when nothing is missing.
pub fn paid_resource_key_message(
    missing: &[&str],
    configure_url: &str,
    contact_url: &str,
) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    Some(format!(
        "The Resource Key in use does not return {}. {} a paid Resource Key. A \
         Resource Key's properties are chosen when it is created and cannot be \
         changed, so create a new Resource Key that includes {} at \
         {configure_url}. A paid Resource Key needs a paid License Key. If you \
         do not have one, contact us at {contact_url}",
        join_names(missing),
        need(missing),
        them(missing)
    ))
}

/// The IP Intelligence properties only the Pro and Bespoke Resource Keys
/// return. Every other IP Intelligence property an example asks for is in any
/// paid Resource Key, which is an Essentials, Pro, or Bespoke key.
const IP_PRO_ONLY_PROPERTIES: &[&str] = &[
    "RegisteredName",
    "RegisteredOwner",
    "RegisteredCountry",
    "IpRangeStart",
    "IpRangeEnd",
    "CountryCode",
    "Region",
    "State",
    "IsHosted",
    "IsVPN",
    "Mcc",
];

/// The message an IP Intelligence cloud example prints once when the Resource
/// Key in use does not return some of the properties it asks for. It names
/// them, then, because a Resource Key's properties cannot be changed after it
/// is created, gives `configure_url` to create a new Resource Key that holds
/// the ones needed, and `contact_url` to ask about a paid key. It says a Pro
/// or Bespoke key is needed only when a missing property is in
/// `IP_PRO_ONLY_PROPERTIES`, and otherwise says any paid key will do.
/// `None` when nothing is missing.
pub fn paid_resource_key_message_ip(
    missing: &[&str],
    configure_url: &str,
    contact_url: &str,
) -> Option<String> {
    if missing.is_empty() {
        return None;
    }
    let pro_only: Vec<&str> = missing
        .iter()
        .copied()
        .filter(|name| {
            IP_PRO_ONLY_PROPERTIES
                .iter()
                .any(|pro| pro.eq_ignore_ascii_case(name))
        })
        .collect();
    let which_key = if pro_only.is_empty() {
        format!(
            "Any paid Resource Key includes {}, so contact us about one at \
             {contact_url}",
            them(missing)
        )
    } else {
        format!(
            "{} {} only in the Pro and Bespoke Resource Keys, so contact us \
             about one at {contact_url}",
            join_names(&pro_only),
            if pro_only.len() == 1 { "is" } else { "are" }
        )
    };
    Some(format!(
        "The Resource Key in use does not return {}. A Resource Key's \
         properties cannot be changed after it is created, so create a new \
         Resource Key that includes the ones you need at {configure_url}. \
         {which_key}",
        join_names(missing)
    ))
}

/// The start of the sentence that says what `missing` needs, `It needs` for
/// one property and `They need` for more.
fn need(missing: &[&str]) -> &'static str {
    if missing.len() == 1 {
        "It needs"
    } else {
        "They need"
    }
}

/// `it` for one property and `them` for more, to refer back to a named list.
fn them(missing: &[&str]) -> &'static str {
    if missing.len() == 1 {
        "it"
    } else {
        "them"
    }
}

/// `names` as a list for a sentence, such as `A, B and C`.
fn join_names(names: &[&str]) -> String {
    match names {
        [] => String::new(),
        [only] => (*only).to_owned(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use fiftyone_pipeline_core::{
        EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, PropertyMetaData,
        PropertyValueType,
    };
    use std::sync::Arc;

    /// An element whose property list is known only once `loaded` is true,
    /// as a cloud engine's is once it has read it from the cloud.
    struct StubCloudElement {
        loaded: bool,
        filter: EvidenceKeyFilterWhitelist,
        properties: Vec<PropertyMetaData>,
    }

    impl FlowElement for StubCloudElement {
        fn process(&self, _data: &mut FlowData) -> fiftyone_pipeline_core::Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            "stub"
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.filter
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &self.properties
        }
        fn properties_loaded(&self) -> bool {
            self.loaded
        }
    }

    fn pipeline_with(loaded: bool) -> Arc<Pipeline> {
        let element = StubCloudElement {
            loaded,
            filter: EvidenceKeyFilterWhitelist::new(Vec::<String>::new()),
            properties: vec![PropertyMetaData::new(
                "IsMobile",
                "stub",
                PropertyValueType::Bool,
            )],
        };
        Pipeline::builder()
            .add_element(Arc::new(element) as Arc<dyn FlowElement>)
            .build()
            .expect("the pipeline builds")
    }

    /// The properties are given once the element has read them, and not
    /// before, so an example never names properties it cannot know about.
    #[test]
    fn element_properties_waits_for_the_list_to_be_read() {
        assert_eq!(
            element_properties(&pipeline_with(true), "STUB"),
            Some(vec!["IsMobile".to_owned()])
        );
        assert_eq!(element_properties(&pipeline_with(false), "stub"), None);
    }

    fn available() -> Vec<String> {
        vec!["IsMobile".to_owned(), "PlatformName".to_owned()]
    }

    #[test]
    fn availability_ignores_case() {
        assert!(is_available("ismobile", &available()));
        assert!(!is_available("HardwareVendor", &available()));
    }

    #[test]
    fn missing_keeps_the_order_asked_for() {
        let wanted = ["HardwareVendor", "IsMobile", "PriceBand"];
        assert_eq!(
            missing_properties(&wanted, &available()),
            vec!["HardwareVendor", "PriceBand"]
        );
    }

    #[test]
    fn nothing_missing_gives_no_message() {
        assert_eq!(enterprise_data_file_message(&[], "https://x"), None);
    }

    #[test]
    fn the_message_names_each_property_and_the_link() {
        let message = enterprise_data_file_message(&["A", "B", "C"], "https://x").unwrap();
        assert!(message.contains("does not carry A, B and C."));
        assert!(message.contains("They need the Enterprise data file."));
        assert!(message.ends_with("https://x"));
        let one = enterprise_data_file_message(&["A"], "https://x").unwrap();
        assert!(one.contains("does not carry A. It needs"));
    }

    #[test]
    fn nothing_missing_gives_no_paid_resource_key_message() {
        assert_eq!(
            paid_resource_key_message(&[], "https://configure", "https://contact"),
            None
        );
        assert_eq!(
            paid_resource_key_message_ip(&[], "https://configure", "https://contact"),
            None
        );
    }

    #[test]
    fn the_paid_resource_key_message_creates_a_new_key_and_links_to_contact_us() {
        let message =
            paid_resource_key_message(&["A", "B"], "https://configure", "https://contact").unwrap();
        assert_eq!(
            message,
            "The Resource Key in use does not return A and B. They need a paid \
             Resource Key. A Resource Key's properties are chosen when it is \
             created and cannot be changed, so create a new Resource Key that \
             includes them at https://configure. A paid Resource Key needs a \
             paid License Key. If you do not have one, contact us at \
             https://contact"
        );
        let one =
            paid_resource_key_message(&["A"], "https://configure", "https://contact").unwrap();
        assert!(one.contains("does not return A. It needs a paid Resource Key."));
        assert!(one.contains("create a new Resource Key that includes it at https://configure."));
    }

    #[test]
    fn the_ip_message_names_pro_and_bespoke_when_a_pro_only_property_is_missing() {
        let message = paid_resource_key_message_ip(
            &["Region", "Town", "State"],
            "https://configure",
            "https://contact",
        )
        .unwrap();
        assert_eq!(
            message,
            "The Resource Key in use does not return Region, Town and State. A \
             Resource Key's properties cannot be changed after it is created, \
             so create a new Resource Key that includes the ones you need at \
             https://configure. Region and State are only in the Pro and \
             Bespoke Resource Keys, so contact us about one at https://contact"
        );
        let one = paid_resource_key_message_ip(&["State"], "https://configure", "https://contact")
            .unwrap();
        assert!(one.contains("State is only in the Pro and Bespoke Resource Keys"));
        let network = paid_resource_key_message_ip(
            &["RegisteredName", "CountryCode3"],
            "https://configure",
            "https://contact",
        )
        .unwrap();
        assert!(network.contains("RegisteredName is only in the Pro and Bespoke"));
    }

    /// A key that lacks only properties an Essentials key has is told any paid
    /// key will do, and is not told it needs a Pro or Bespoke key.
    #[test]
    fn the_ip_message_says_any_paid_key_when_only_essentials_properties_are_missing() {
        let message = paid_resource_key_message_ip(
            &["Town", "Latitude"],
            "https://configure",
            "https://contact",
        )
        .unwrap();
        assert_eq!(
            message,
            "The Resource Key in use does not return Town and Latitude. A \
             Resource Key's properties cannot be changed after it is created, \
             so create a new Resource Key that includes the ones you need at \
             https://configure. Any paid Resource Key includes them, so contact \
             us about one at https://contact"
        );
        assert!(!message.contains("Pro"));
        let one = paid_resource_key_message_ip(&["Town"], "https://configure", "https://contact")
            .unwrap();
        assert!(one.contains("Any paid Resource Key includes it, so contact us"));
    }

    #[test]
    fn missing_paid_names_a_paid_property_a_shorter_list_would_miss() {
        // The example shows free and paid properties together. A key that
        // returns only the free ones is missing the paid ones, among them
        // PlatformName, which a list of HardwareVendor alone would leave out.
        let shown = ["IsMobile", "HardwareVendor", "BrowserName", "PlatformName"];
        let free = ["IsMobile", "DeviceType"];
        let available = vec!["IsMobile".to_owned()];
        assert_eq!(
            missing_paid_properties(&shown, &free, &available),
            vec!["HardwareVendor", "BrowserName", "PlatformName"]
        );
    }

    #[test]
    fn missing_paid_holds_back_a_missing_free_property() {
        // DeviceType is free, so a key that returns everything the example
        // shows but DeviceType needs no paid Resource Key and is not named.
        let shown = ["IsMobile", "DeviceType", "HardwareVendor"];
        let free = ["IsMobile", "DeviceType"];
        let available = vec!["IsMobile".to_owned(), "HardwareVendor".to_owned()];
        assert!(missing_paid_properties(&shown, &free, &available).is_empty());
    }
}
