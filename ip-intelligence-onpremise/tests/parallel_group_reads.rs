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

//! The elements of a parallel group do not get the IP Intelligence data the
//! on-premise engine added before the group from the reads of `FlowData`
//! that need no `unsafe`.
//!
//! The data reads its values from the engine's results, so its type is not
//! `Sync`, and the parallel processing specification makes a member that
//! reads it responsible for the thread safety of those reads. So `get`,
//! `get_str`, `get_from_element` and `get_evidence_or_property` leave it
//! out, and the members read it with the `unsafe` reads, sharing a lock of
//! their own while they read. Skips when the ASN data file is absent.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fiftyone_ip_intelligence_onpremise::{
    IpIntelligenceOnPremiseEngine, IP_DATA_KEY, IP_DATA_KEY_NAME,
};
use fiftyone_native::PerformanceProfile;
use fiftyone_pipeline_core::{
    Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
    PropertyMetaData, PropertyValue, Result,
};

/// The ASN file in the data repository.
const ASN_FILE_NAME: &str = "51Degrees-IPIV4AsnIpiV41.ipi";

/// The ASN file in the data repository inside the `cxx` submodule.
fn asn_file() -> Option<PathBuf> {
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        let candidate = dir.join("cxx/data/ip-intelligence").join(ASN_FILE_NAME);
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// An element of the group that checks the safe reads leave the IP data
/// from before the group out, then reads Asn with the `unsafe` read.
struct Member {
    key: &'static str,
    engine: Arc<IpIntelligenceOnPremiseEngine>,
    /// The lock every member that reads the IP data shares, and holds while
    /// it reads, so that no two read the data at once.
    reading: Arc<Mutex<()>>,
    filter: EvidenceKeyFilterWhitelist,
    read: Mutex<Option<std::result::Result<PropertyValue, String>>>,
}

impl FlowElement for Member {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let engine: &dyn FlowElement = self.engine.as_ref();
        assert!(
            data.get(IP_DATA_KEY).is_none(),
            "the IP data is not Sync, so get does not give it"
        );
        assert!(
            data.get(IpIntelligenceOnPremiseEngine::DATA_KEY).is_none(),
            "nor through the engine's own key"
        );
        assert!(data.get_str(IP_DATA_KEY_NAME).is_none(), "nor get_str");
        assert!(
            data.get_from_element(engine).is_none(),
            "nor get_from_element"
        );
        assert!(
            data.get_evidence_or_property("asn").is_err(),
            "nor does get_evidence_or_property search it"
        );
        let _reading = self.reading.lock().unwrap();
        // SAFETY: every member of the group that reads the IP data holds
        // `reading` while it reads, so no two read it at once.
        let asn = unsafe { data.get_str_unchecked(IP_DATA_KEY_NAME) }
            .expect("the IP data from before the group")
            .get("asn")
            .map_err(|error| error.message);
        *self.read.lock().unwrap() = Some(asn);
        Ok(())
    }

    fn data_key(&self) -> &str {
        self.key
    }

    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.filter
    }

    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

#[test]
fn group_members_get_the_on_premise_data_only_from_the_unsafe_reads() {
    let Some(path) = asn_file() else {
        eprintln!("skipping: no ASN data file in the data repository");
        return;
    };
    let engine = Arc::new(
        IpIntelligenceOnPremiseEngine::builder(&path)
            .performance_profile(PerformanceProfile::HighPerformance)
            .auto_update(false)
            .file_system_watcher(false)
            .build()
            .expect("the data file loads"),
    );
    let reading = Arc::new(Mutex::new(()));
    let members: Vec<Arc<Member>> = ["first", "second"]
        .into_iter()
        .map(|key| {
            Arc::new(Member {
                key,
                engine: Arc::clone(&engine),
                reading: Arc::clone(&reading),
                filter: EvidenceKeyFilterWhitelist::default(),
                read: Mutex::new(None),
            })
        })
        .collect();
    let pipeline = Pipeline::builder()
        .add_element(Arc::clone(&engine) as Arc<dyn FlowElement>)
        .add_parallel_elements(
            members
                .iter()
                .map(|member| Arc::clone(member) as Arc<dyn FlowElement>),
        )
        .build()
        .expect("the pipeline builds");

    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("query.client-ip", "1.1.1.1")
            .build(),
    );
    data.process().expect("processing succeeds");
    assert!(data.errors().is_empty(), "{:?}", data.errors());
    let expected = data
        .get(IP_DATA_KEY)
        .expect("after the group, the IP data reads as usual")
        .get("asn")
        .map_err(|error| error.message);
    for member in &members {
        assert_eq!(
            member.read.lock().unwrap().clone(),
            Some(expected.clone()),
            "{}",
            member.key
        );
    }
}
