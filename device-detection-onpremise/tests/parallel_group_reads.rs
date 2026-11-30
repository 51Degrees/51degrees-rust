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

//! Three elements of a parallel group read the device data the engine added
//! before the group, from several threads at once, two by name and one by
//! type. Device data reads its values from the engine's results, and reading
//! a value writes into them, so the group must never let two elements read
//! the device data at the same time. Run under ThreadSanitizer, this shows
//! any data race between the readers. Skips when the Lite Hash data file is
//! absent.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use fiftyone_device_detection_onpremise::DeviceDetectionOnPremiseEngineBuilder;
use fiftyone_device_detection_shared::DEVICE_DATA_KEY;
use fiftyone_native::PerformanceProfile;
use fiftyone_pipeline_core::{
    ElementData, Evidence, EvidenceKeyFilter, EvidenceKeyFilterWhitelist, FlowData, FlowElement,
    NoValueError, Pipeline, PropertyMetaData, PropertyValue, Result,
};

/// How many times the pipeline processes each User-Agent, so the two
/// readers overlap often enough for a race to show.
const ROUNDS_PER_USER_AGENT: usize = 50;

/// The User-Agents the engine detects, a phone, a desktop and a tablet.
const USER_AGENTS: [&str; 3] = [
    "Mozilla/5.0 (iPhone; CPU iPhone OS 17_0 like Mac OS X) AppleWebKit/605.1.15 \
     (KHTML, like Gecko) Version/17.0 Mobile/15E148 Safari/604.1",
    "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
    "Mozilla/5.0 (Linux; Android 13; SM-X700) AppleWebKit/537.36 \
     (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36",
];

/// Every device property and its value or no value reason, in the order the
/// device data lists them.
type Answers = Vec<(String, std::result::Result<PropertyValue, NoValueError>)>;

/// Every property of `data`, read in its order.
fn read_all(data: &dyn ElementData) -> Answers {
    data.keys()
        .into_iter()
        .map(|name| {
            let value = data.get(&name);
            (name, value)
        })
        .collect()
}

/// An element of the group that reads every property of the device data
/// from before the group and keeps what it read. It reads the data by type
/// where `typed`, and by name otherwise.
struct Reader {
    key: &'static str,
    typed: bool,
    filter: EvidenceKeyFilterWhitelist,
    read: Mutex<Option<Answers>>,
}

impl Reader {
    fn new(key: &'static str, typed: bool) -> Arc<Self> {
        Arc::new(Reader {
            key,
            typed,
            filter: EvidenceKeyFilterWhitelist::default(),
            read: Mutex::new(None),
        })
    }

    /// What this element read the last time it processed.
    fn last_read(&self) -> Option<Answers> {
        self.read.lock().unwrap().clone()
    }
}

impl FlowElement for Reader {
    fn process(&self, data: &mut FlowData) -> Result<()> {
        let read = if self.typed {
            data.with_data(DEVICE_DATA_KEY, |device| read_all(device))
        } else {
            data.get_str(DEVICE_DATA_KEY.name()).map(read_all)
        };
        *self.read.lock().unwrap() = Some(read.expect("the device data from before the group"));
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

/// The Lite Hash data file `_51DEGREES_DD_PATH` names, or else the one in the
/// `cxx` submodule found from this crate's directory upwards.
fn lite_data_file() -> Option<PathBuf> {
    if let Some(path) = std::env::var("_51DEGREES_DD_PATH")
        .ok()
        .map(PathBuf::from)
        .filter(|path| path.is_file())
    {
        return Some(path);
    }
    let mut dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"));
    loop {
        let candidate = dir.join("cxx/data/device-detection/51Degrees-LiteV4.1.hash");
        if candidate.is_file() {
            return Some(candidate);
        }
        if !dir.pop() {
            return None;
        }
    }
}

/// Every reader of a group gets every value the device data gives, each
/// time, while they read at the same time.
#[test]
fn group_members_read_the_device_data_from_before_the_group() {
    let Some(data_file) = lite_data_file() else {
        eprintln!("skipping: no Lite Hash data file (set _51DEGREES_DD_PATH)");
        return;
    };
    let engine = DeviceDetectionOnPremiseEngineBuilder::new(data_file)
        .performance_profile(PerformanceProfile::HighPerformance)
        .build()
        .expect("the engine builds over the Lite file");
    let first = Reader::new("first", false);
    let second = Reader::new("second", false);
    let typed = Reader::new("typed", true);
    let pipeline = Pipeline::builder()
        .add_element(engine)
        .add_parallel_elements(vec![
            Arc::clone(&first) as Arc<dyn FlowElement>,
            Arc::clone(&second) as Arc<dyn FlowElement>,
            Arc::clone(&typed) as Arc<dyn FlowElement>,
        ])
        .build()
        .expect("the pipeline builds");
    for user_agent in USER_AGENTS {
        for _ in 0..ROUNDS_PER_USER_AGENT {
            let evidence = Evidence::builder()
                .add("header.user-agent", user_agent)
                .build();
            let mut data = pipeline.create_flow_data_with(evidence);
            data.process().expect("processing succeeds");
            let device = data.get(DEVICE_DATA_KEY).expect("the device data");
            let expected = read_all(device);
            assert!(!expected.is_empty(), "the device data lists properties");
            assert_eq!(first.last_read().as_ref(), Some(&expected), "{user_agent}");
            assert_eq!(second.last_read().as_ref(), Some(&expected), "{user_agent}");
            assert_eq!(typed.last_read().as_ref(), Some(&expected), "{user_agent}");
        }
    }
}
