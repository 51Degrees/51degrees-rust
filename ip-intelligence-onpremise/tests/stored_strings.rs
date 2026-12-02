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

//! The on-premise engine gives the string the data file stores for each
//! property beside the value parsed from it, and that string is the text
//! the native results give for the property's value.

use std::path::PathBuf;
use std::sync::Arc;

use fiftyone_ip_intelligence_onpremise::{
    IpIntelligenceDataBase, IpIntelligenceOnPremiseEngineBuilder, IP_DATA_KEY,
};
use fiftyone_ip_intelligence_shared::{declared_property_value_type, WEIGHTED_PROPERTY_VALUE_TYPE};
use fiftyone_native::ipi::{Manager, PropertyRead};
use fiftyone_native::PerformanceProfile;
use fiftyone_pipeline_core::{Evidence, FlowElement, Pipeline};

/// Addresses with values in the ASN file and one without.
const ADDRESSES: &[&str] = &[
    "1.1.1.1",
    "8.8.8.8",
    "2606:4700:4700::1111",
    "185.28.167.77",
    "0.0.0.0",
];

/// The ASN file in the data repository inside the `cxx` submodule, or the
/// file `_51DEGREES_IPI_PATH` names.
fn data_file() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("_51DEGREES_IPI_PATH") {
        let path = PathBuf::from(path.trim());
        if path.is_file() {
            return Some(path);
        }
    }
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .to_path_buf();
    let path = root.join("cxx/data/ip-intelligence/51Degrees-IPIV4AsnIpiV41.ipi");
    path.is_file().then_some(path)
}

fn evidence(address: &str) -> Evidence {
    Evidence::builder().add("query.client-ip", address).build()
}

fn lookup(pipeline: &Arc<Pipeline>, address: &str) -> IpIntelligenceDataBase {
    let mut data = pipeline.create_flow_data_with(evidence(address));
    data.process().expect("processing succeeds");
    data.get(IP_DATA_KEY)
        .expect("the engine gives IP data")
        .clone()
}

/// For every property of every address, the string the engine gives is the
/// text of the plain value the native results read, and a property read as
/// a weighted list or with no value gives no stored string of its own.
#[test]
fn the_stored_string_is_the_text_the_results_read() {
    let Some(path) = data_file() else {
        eprintln!("no IP Intelligence data file found; skipping stored strings");
        return;
    };
    let engine = IpIntelligenceOnPremiseEngineBuilder::new(&path)
        .performance_profile(PerformanceProfile::Default)
        .auto_update(false)
        .file_system_watcher(false)
        .build()
        .expect("the engine builds");
    let element: Arc<dyn FlowElement> = Arc::new(engine);
    let pipeline = Pipeline::builder()
        .add_element(element)
        .build()
        .expect("the pipeline builds");
    let manager = Manager::open(&path, PerformanceProfile::Default).expect("data file loads");
    let names = manager.available_property_names();
    let mut compared = 0;
    for address in ADDRESSES {
        let data = lookup(&pipeline, address);
        let strings = data
            .values_as_string()
            .expect("on-premise data holds strings");
        let mut results = manager.create_results().expect("results allocate");
        results
            .process_client_ip_evidence(&evidence(address))
            .expect("the lookup runs");
        for name in &names {
            if declared_property_value_type(name) == Some(WEIGHTED_PROPERTY_VALUE_TYPE) {
                continue;
            }
            let index = manager
                .required_property_index(name)
                .expect("an available property has an index");
            if !results
                .has_values_by_index(index)
                .expect("the index is in range")
            {
                continue;
            }
            let read = results
                .read_property_by_index(index)
                .expect("the property reads");
            if matches!(read, PropertyRead::Weighted(_) | PropertyRead::Absent) {
                continue;
            }
            let text = results
                .values_weighted_by_index(index)
                .expect("the values read")
                .into_iter()
                .next()
                .map(|(text, _)| text);
            let stored = strings.value_as_string(name);
            assert_eq!(stored.value().ok().cloned(), text, "{name} of {address}");
            compared += 1;
        }
    }
    assert!(compared > 0, "some plain property had a value");
}

/// A string property gives its own value as its stored string.
#[test]
fn a_string_property_gives_its_own_value() {
    let Some(path) = data_file() else {
        eprintln!("no IP Intelligence data file found; skipping stored strings");
        return;
    };
    let engine = IpIntelligenceOnPremiseEngineBuilder::new(&path)
        .auto_update(false)
        .file_system_watcher(false)
        .build()
        .expect("the engine builds");
    let element: Arc<dyn FlowElement> = Arc::new(engine);
    let pipeline = Pipeline::builder()
        .add_element(element)
        .build()
        .expect("the pipeline builds");
    let data = lookup(&pipeline, "1.1.1.1");
    let strings = data
        .values_as_string()
        .expect("on-premise data holds strings");
    let asn = data.string("Asn");
    assert_eq!(
        strings.value_as_string("Asn").value().ok(),
        asn.value().ok(),
        "a string property gives its own value"
    );
}
