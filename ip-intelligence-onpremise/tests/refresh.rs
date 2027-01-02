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

//! A refresh to a data file of another tier leaves the engine reporting the
//! tier and the publish date an engine built on that file reports, and its
//! properties, with only those the first data file names available, because
//! an engine built with no names keeps the names of the first file it loads.
//!
//! The test needs the ASN file `_51DEGREES_IPI_PATH` names and the Lite file
//! `51Degrees-LiteV41.ipi` beside it, and skips with a note when either is
//! missing.

use std::path::PathBuf;
use std::sync::Arc;

use fiftyone_ip_intelligence_onpremise::{IpIntelligenceOnPremiseEngine, IP_DATA_KEY};
use fiftyone_native::PerformanceProfile;
use fiftyone_pipeline_core::{ElementData, FlowElement, Pipeline};
use fiftyone_pipeline_engines::{AspectEngine, OnPremiseAspectEngine};

/// The properties a lookup adds, which hold the address looked up rather
/// than anything in the data file.
const ADDED_PROPERTIES: [&str; 2] = ["Ip", "IpV6"];

/// The ASN file and the Lite file beside it.
fn data_files() -> Option<(PathBuf, PathBuf)> {
    let asn = PathBuf::from(std::env::var("_51DEGREES_IPI_PATH").ok()?);
    let lite = asn.parent()?.join("51Degrees-LiteV41.ipi");
    (asn.is_file() && lite.is_file()).then_some((asn, lite))
}

/// An engine that holds the whole data set in memory, so its data file can
/// be replaced on every platform.
fn engine(path: &PathBuf) -> IpIntelligenceOnPremiseEngine {
    IpIntelligenceOnPremiseEngine::builder(path)
        .performance_profile(PerformanceProfile::InMemory)
        .auto_update(false)
        .build()
        .expect("the data file loads")
}

#[test]
fn a_refresh_reports_the_tier_and_publish_date_of_the_new_data_file() {
    let Some((asn, lite)) = data_files() else {
        eprintln!(
            "skipping the refresh test: set _51DEGREES_IPI_PATH to the ASN file, with \
             51Degrees-LiteV41.ipi beside it"
        );
        return;
    };
    let dir = std::env::temp_dir().join(format!("fiftyone-ipi-refresh-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("51Degrees.ipi");
    std::fs::copy(&asn, &path).unwrap();

    let refreshed = engine(&path);
    let asn_tier = refreshed.data_source_tier().to_owned();
    let asn_names = refreshed.available_property_names();
    std::fs::copy(&lite, &path).unwrap();
    refreshed.refresh(None).expect("the Lite file loads");
    let built = engine(&path);

    assert_ne!(built.data_source_tier(), asn_tier, "the files share a tier");
    assert_eq!(refreshed.data_source_tier(), built.data_source_tier());
    assert_eq!(refreshed.data_file_published(), built.data_file_published());
    let refreshed_properties = refreshed.aspect_properties();
    let built_properties = built.aspect_properties();
    assert_eq!(refreshed_properties.len(), built_properties.len());
    for (got, want) in refreshed_properties.iter().zip(built_properties) {
        let name = want.name();
        assert_eq!(got.name(), name);
        let named = asn_names.iter().any(|asn| asn.eq_ignore_ascii_case(name));
        let added = ADDED_PROPERTIES.contains(&name);
        assert_eq!(
            got.available(),
            want.available() && (named || added),
            "{name}"
        );
    }

    drop(refreshed);
    drop(built);
    let _ = std::fs::remove_dir_all(&dir);
}

/// IP Intelligence data made before a refresh gives the property list of the
/// data file it was made from, and data made after it gives the engine's new
/// list.
#[test]
fn ip_data_keeps_the_property_list_it_was_made_from() {
    let Some((asn, lite)) = data_files() else {
        eprintln!(
            "skipping the property list test: set _51DEGREES_IPI_PATH to the ASN file, \
             with 51Degrees-LiteV41.ipi beside it"
        );
        return;
    };
    let engine = Arc::new(engine(&asn));
    let element: Arc<dyn FlowElement> = engine.clone();
    let pipeline = Pipeline::builder().add_element(element).build().unwrap();
    let before = engine.properties().to_vec();
    let mut earlier = pipeline.create_flow_data();
    earlier.process().unwrap();
    let data = std::fs::read(&lite).unwrap();
    engine
        .refresh_from_memory(None, &data)
        .expect("the Lite data loads");
    drop(data);
    let mut later = pipeline.create_flow_data();
    later.process().unwrap();

    assert_ne!(engine.properties(), before);
    let earlier = earlier.get(IP_DATA_KEY).unwrap();
    assert_eq!(earlier.source_properties(), Some(&*before));
    let later = later.get(IP_DATA_KEY).unwrap();
    assert!(std::ptr::eq(
        later.source_properties().expect("the data holds a list"),
        engine.properties()
    ));
}
