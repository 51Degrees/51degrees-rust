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

//! Where the element goes in a pipeline. It sets IsCrawler in device
//! detection's data, so it goes after device detection and outside any
//! parallel group, as the specification's "Where the Element goes in the
//! Pipeline" section says. The build warns where device detection comes
//! after it, reading the order the pipeline runs in, with or without a
//! parallel group, and where the element is a member of a group, since a
//! member writes only its own element data.

use fiftyone_agent_signature_test_helpers as common;

use std::sync::{Arc, Mutex, OnceLock};

use fiftyone_agent_signature::constants::DEVICE_DATA_KEY;
use fiftyone_agent_signature::AgentSignatureElement;
use fiftyone_pipeline_core::{
    EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement, Pipeline,
    PropertyMetaData, Result,
};

use common::*;

/// Keeps the warnings written while the tests run.
struct Recorder;

fn warnings() -> &'static Mutex<Vec<String>> {
    static WARNINGS: OnceLock<Mutex<Vec<String>>> = OnceLock::new();
    WARNINGS.get_or_init(|| Mutex::new(Vec::new()))
}

impl log::Log for Recorder {
    fn enabled(&self, metadata: &log::Metadata<'_>) -> bool {
        metadata.level() <= log::Level::Warn
    }

    fn log(&self, record: &log::Record<'_>) {
        if self.enabled(record.metadata()) {
            warnings().lock().unwrap().push(record.args().to_string());
        }
    }

    fn flush(&self) {}
}

/// The warnings written so far that name the device data, as the number
/// that say device detection comes after the element and the number that
/// say the element is a member of a parallel group.
fn device_warnings() -> (usize, usize) {
    let warnings = warnings().lock().unwrap();
    let device = || {
        warnings
            .iter()
            .filter(|message| message.contains("'device' element data"))
    };
    (
        device()
            .filter(|message| message.contains("comes after it"))
            .count(),
        device()
            .filter(|message| message.contains("member of a parallel group"))
            .count(),
    )
}

/// An element that stands in for device detection, under the device data
/// key, and adds nothing.
struct DeviceDetection(EvidenceKeyFilterWhitelist);

impl FlowElement for DeviceDetection {
    fn process(&self, _data: &mut FlowData) -> Result<()> {
        Ok(())
    }
    fn data_key(&self) -> &str {
        DEVICE_DATA_KEY
    }
    fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
        &self.0
    }
    fn properties(&self) -> &[PropertyMetaData] {
        &[]
    }
}

fn device_detection() -> Arc<dyn FlowElement> {
    Arc::new(DeviceDetection(EvidenceKeyFilterWhitelist::default()))
}

fn element() -> Arc<dyn FlowElement> {
    Arc::new(
        AgentSignatureElement::builder()
            .set_http_client(Arc::new(FakeClient::default()))
            .build()
            .expect("the element"),
    )
}

/// One test, so that no other pipeline built in this binary writes a
/// warning while it counts them.
#[test]
fn the_element_warns_where_device_detection_runs_after_it_or_beside_it() {
    static RECORDER: Recorder = Recorder;
    let _ = log::set_logger(&RECORDER);
    log::set_max_level(log::LevelFilter::Warn);

    // Device detection before the element gives no warning.
    Pipeline::builder()
        .add_element(device_detection())
        .add_element(element())
        .build()
        .expect("device detection before the element");
    assert_eq!(device_warnings(), (0, 0));

    // Device detection after the element gives one, and the pipeline is
    // still built.
    Pipeline::builder()
        .add_element(element())
        .add_element(device_detection())
        .build()
        .expect("device detection after the element");
    assert_eq!(device_warnings(), (1, 0));

    // A group runs at its place in the order, so device detection in a group
    // before the element gives no warning.
    Pipeline::builder()
        .add_parallel_elements([device_detection(), element_under("one")])
        .add_element(element())
        .build()
        .expect("device detection in a group before the element");
    assert_eq!(device_warnings(), (1, 0));

    // The element in a group before device detection gives one.
    Pipeline::builder()
        .add_parallel_elements([element(), element_under("one")])
        .add_element(device_detection())
        .build()
        .expect("the element in a group before device detection");
    assert_eq!(device_warnings(), (2, 0));

    // The two in one group give the member warning.
    Pipeline::builder()
        .add_parallel_elements([element(), device_detection()])
        .build()
        .expect("both in one group");
    assert_eq!(device_warnings(), (2, 1));

    // Device detection in a group after the element gives one.
    Pipeline::builder()
        .add_element(element())
        .add_parallel_elements([device_detection(), element_under("one")])
        .build()
        .expect("device detection in a group after the element");
    assert_eq!(device_warnings(), (3, 1));

    // An unrelated group changes nothing, before or after the two.
    Pipeline::builder()
        .add_element(element())
        .add_element(device_detection())
        .add_parallel_elements([element_under("one"), element_under("two")])
        .build()
        .expect("device detection after the element, a group after both");
    assert_eq!(device_warnings(), (4, 1));
    Pipeline::builder()
        .add_parallel_elements([element_under("one"), element_under("two")])
        .add_element(element())
        .add_element(device_detection())
        .build()
        .expect("a group, then device detection after the element");
    assert_eq!(device_warnings(), (5, 1));
    Pipeline::builder()
        .add_parallel_elements([element_under("one"), element_under("two")])
        .add_element(device_detection())
        .add_element(element())
        .build()
        .expect("a group, then device detection before the element");
    assert_eq!(device_warnings(), (5, 1));

    // Device detection, then the element in a group, gives the member
    // warning.
    Pipeline::builder()
        .add_element(device_detection())
        .add_parallel_elements([element(), element_under("one")])
        .build()
        .expect("device detection, then the element in a group");
    assert_eq!(device_warnings(), (5, 2));
}

/// An element that adds nothing under `key`.
fn element_under(key: &'static str) -> Arc<dyn FlowElement> {
    struct Other(&'static str, EvidenceKeyFilterWhitelist);
    impl FlowElement for Other {
        fn process(&self, _data: &mut FlowData) -> Result<()> {
            Ok(())
        }
        fn data_key(&self) -> &str {
            self.0
        }
        fn evidence_key_filter(&self) -> &dyn EvidenceKeyFilter {
            &self.1
        }
        fn properties(&self) -> &[PropertyMetaData] {
            &[]
        }
    }
    Arc::new(Other(key, EvidenceKeyFilterWhitelist::default()))
}
