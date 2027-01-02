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

//! The builder's matching settings and expected concurrency reach the data
//! set, and a refresh keeps them.
//!
//! These run against the Lite Hash data file, or the file `_51DEGREES_DD_PATH`
//! names, and skip with a note when neither is found.

use std::path::PathBuf;
use std::sync::Arc;

use fiftyone_device_detection_onpremise::{
    DeviceDetectionOnPremiseEngine, DeviceDetectionOnPremiseEngineBuilder,
};
use fiftyone_device_detection_shared::{DeviceData, DEVICE_DATA_KEY};
use fiftyone_native::dd::default_concurrency;
use fiftyone_native::PerformanceProfile;
use fiftyone_pipeline_core::{Evidence, FlowElement, Pipeline};
use fiftyone_pipeline_engines::OnPremiseAspectEngine;

/// A desktop Chrome on Windows User-Agent.
const DESKTOP_USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) \
    AppleWebKit/537.36 (KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

/// The difference and the drift the tolerance tests set.
const TOLERANCE: i32 = 10;

/// User-Agents for the tolerance tests to change, short so that one change
/// can leave a component with no match. Moving any of their characters up by
/// one gives a printable character other than `_`.
const SHORT_USER_AGENTS: [&str; 10] = [
    "nothing to match",
    "iPhone",
    "Gecko",
    "Mobile",
    "Linux",
    "Macintosh",
    "Googlebot",
    "Safari/537.36",
    "Firefox/133.0",
    "python-requests/2.31",
];

/// The Hash data file `_51DEGREES_DD_PATH` names, or the Lite file in the
/// `cxx` submodule.
fn data_file() -> Option<PathBuf> {
    if let Ok(path) = std::env::var("_51DEGREES_DD_PATH") {
        let path = PathBuf::from(path);
        if path.is_file() {
            return Some(path);
        }
    }
    let workspace = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .parent()?
        .to_path_buf();
    [workspace.clone(), workspace.parent()?.to_path_buf()]
        .into_iter()
        .map(|root| root.join("cxx/data/device-detection/51Degrees-LiteV4.1.hash"))
        .find(|path| path.is_file())
}

/// The builder for the data file under `HighPerformance`.
fn builder(path: &PathBuf) -> DeviceDetectionOnPremiseEngineBuilder {
    DeviceDetectionOnPremiseEngineBuilder::new(path)
        .performance_profile(PerformanceProfile::HighPerformance)
}

/// The match method, device id, difference, drift and whether the device is
/// mobile, for a User-Agent.
fn detect(
    engine: &Arc<DeviceDetectionOnPremiseEngine>,
    user_agent: &str,
) -> (String, String, i64, i64, Option<bool>) {
    let element: Arc<dyn FlowElement> = engine.clone();
    let pipeline = Pipeline::builder().add_element(element).build().unwrap();
    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", user_agent)
            .build(),
    );
    data.process().unwrap();
    let device = data.get(DEVICE_DATA_KEY).unwrap();
    (
        device.method().value().unwrap().clone(),
        device.device_id().value().unwrap().clone(),
        *device.difference().value().unwrap(),
        *device.drift().value().unwrap(),
        device.is_mobile().value().ok().copied(),
    )
}

/// The matched User-Agents of a detection, which hold the characters each
/// component matched and `_` for the others.
fn matched_user_agents(
    engine: &Arc<DeviceDetectionOnPremiseEngine>,
    user_agent: &str,
) -> Vec<String> {
    let element: Arc<dyn FlowElement> = engine.clone();
    let pipeline = Pipeline::builder().add_element(element).build().unwrap();
    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add("header.user-agent", user_agent)
            .build(),
    );
    data.process().unwrap();
    let device = data.get(DEVICE_DATA_KEY).unwrap();
    let user_agents = device.user_agents();
    user_agents.value().unwrap().clone()
}

#[test]
fn the_graph_settings_choose_the_graph_detection_uses() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping the graph settings");
        return;
    };
    let predictive = builder(&path).build().unwrap();
    assert_eq!(detect(&predictive, DESKTOP_USER_AGENT).0, "PREDICTIVE");

    let performance = builder(&path)
        .use_performance_graph(true)
        .use_predictive_graph(false)
        .build()
        .unwrap();
    assert_eq!(detect(&performance, DESKTOP_USER_AGENT).0, "PERFORMANCE");

    // The performance graph is tried first, so it matches here too.
    let both = builder(&path)
        .use_performance_graph(true)
        .use_predictive_graph(true)
        .build()
        .unwrap();
    assert_eq!(detect(&both, DESKTOP_USER_AGENT).0, "PERFORMANCE");
}

#[test]
fn a_data_set_with_neither_graph_is_refused() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping neither graph");
        return;
    };
    let error = builder(&path)
        .use_performance_graph(false)
        .use_predictive_graph(false)
        .build()
        .err()
        .expect("the C library refuses a configuration with no graph");
    assert!(error.to_string().contains("InvalidConfig"), "{error}");
}

/// Whether the device id `then` names a profile for a component that the
/// device id `first` names none for.
fn gains_a_component(first: &str, then: &str) -> bool {
    first
        .split('-')
        .zip(then.split('-'))
        .any(|(first, then)| first == "0" && then != "0")
}

/// Whether a matched User-Agent holds the character at `index`.
fn holds(matched: &str, index: usize) -> bool {
    matched.as_bytes().get(index).is_some_and(|c| *c != b'_')
}

/// The variants `change` makes of each short User-Agent, given its matched
/// User-Agents, kept where a component the exact engine matches in the short
/// User-Agent has no match in the variant. The engine walks such a component
/// again with its tolerances.
fn unmatched_variants(
    exact: &Arc<DeviceDetectionOnPremiseEngine>,
    change: fn(&str, &[String]) -> Vec<String>,
) -> Vec<String> {
    let mut variants = Vec::new();
    for user_agent in SHORT_USER_AGENTS {
        let device_id = detect(exact, user_agent).1;
        let matched = matched_user_agents(exact, user_agent);
        for variant in change(user_agent, &matched) {
            if gains_a_component(&detect(exact, &variant).1, &device_id) {
                variants.push(variant);
            }
        }
    }
    assert!(!variants.is_empty(), "no change left a component unmatched");
    variants
}

/// Copies of `user_agent` with the last character of a matched substring
/// moved up by one. A substring's hash adds its last character unmultiplied,
/// so the hash moves up by one, which a difference of one or more allows.
fn last_character_moved(user_agent: &str, matched: &[String]) -> Vec<String> {
    (0..user_agent.len())
        .filter(|&end| {
            matched.iter().any(|m| holds(m, end))
                && !matched.iter().any(|m| holds(m, end) && holds(m, end + 1))
        })
        .map(|end| {
            let mut bytes = user_agent.as_bytes().to_vec();
            bytes[end] += 1;
            String::from_utf8(bytes).unwrap()
        })
        .collect()
}

/// Copies of `user_agent` moved right by up to the tolerance, with spaces in
/// front, and left by up to the tolerance where no matched character is cut
/// off, which a drift of the tolerance allows.
fn moved(user_agent: &str, matched: &[String]) -> Vec<String> {
    let most = TOLERANCE as usize;
    let first = (0..user_agent.len())
        .find(|&index| matched.iter().any(|m| holds(m, index)))
        .unwrap_or(0);
    let right = (1..=most).map(|places| format!("{}{user_agent}", " ".repeat(places)));
    let left = (1..=first.min(most)).map(|places| user_agent[places..].to_string());
    right.chain(left).collect()
}

// The engine never applies its tolerances to the first node of a graph, so a
// variant whose changed substring belongs to that node may stay unmatched.
// The tolerance tests therefore ask for a match in at least one variant, not
// in every one.

#[test]
fn a_difference_lets_a_match_with_that_difference_through() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping difference");
        return;
    };
    let exact = builder(&path).build().unwrap();
    let loose = builder(&path).difference(TOLERANCE).build().unwrap();
    let variants = unmatched_variants(&exact, last_character_moved);
    let mut matches = 0;
    for variant in &variants {
        let (_, exact_id, difference, drift, _) = detect(&exact, variant);
        assert_eq!((difference, drift), (0, 0), "{variant}");
        let (_, loose_id, difference, drift, _) = detect(&loose, variant);
        assert_eq!(drift, 0, "{variant}");
        if gains_a_component(&exact_id, &loose_id) {
            assert!(difference > 0, "{variant}: {difference}");
            matches += 1;
        }
    }
    assert!(matches > 0, "a difference matched none of {variants:?}");
}

#[test]
fn a_drift_lets_a_match_with_that_drift_through() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping drift");
        return;
    };
    let exact = builder(&path).build().unwrap();
    let loose = builder(&path).drift(TOLERANCE).build().unwrap();
    let variants = unmatched_variants(&exact, moved);
    let mut matches = 0;
    for variant in &variants {
        let (_, exact_id, difference, drift, _) = detect(&exact, variant);
        assert_eq!((difference, drift), (0, 0), "{variant}");
        let (_, loose_id, difference, drift, _) = detect(&loose, variant);
        assert_eq!(difference, 0, "{variant}");
        if gains_a_component(&exact_id, &loose_id) {
            assert!(drift > 0, "{variant}: {drift}");
            matches += 1;
        }
    }
    assert!(matches > 0, "a drift matched none of {variants:?}");
}

#[test]
fn allow_unmatched_gives_the_default_profiles() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping allow unmatched");
        return;
    };
    let unmatched = builder(&path).build().unwrap();
    let (method, device_id, _, _, is_mobile) = detect(&unmatched, "");
    assert_eq!((method.as_str(), device_id.as_str()), ("NONE", "0-0-0-0"));
    assert_eq!(is_mobile, None);

    let defaulted = builder(&path).allow_unmatched(true).build().unwrap();
    let (method, device_id, _, _, is_mobile) = detect(&defaulted, "");
    assert_eq!(method, "NONE");
    assert!(device_id.split('-').all(|id| id != "0"), "{device_id}");
    assert_eq!(is_mobile, Some(false));
}

#[test]
fn matched_user_agents_are_recorded_unless_turned_off() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping matched User-Agents");
        return;
    };
    let recorded = builder(&path).build().unwrap();
    assert!(!matched_user_agents(&recorded, DESKTOP_USER_AGENT).is_empty());

    let off = builder(&path)
        .update_matched_user_agent(false)
        .build()
        .unwrap();
    assert_eq!(
        matched_user_agents(&off, DESKTOP_USER_AGENT),
        Vec::<String>::new()
    );
    assert_eq!(off.hash_options().update_matched_user_agent, Some(false));
}

/// Checks a count against what the operating system says. This process can be
/// held to fewer processors than the machine has, so `available_parallelism`
/// gives as many at most. Linux also lists those that are online, as ranges
/// such as `0-3,8`, which is what the GNU C library counts.
fn assert_is_the_processors_of_the_machine(count: u16) {
    let count = usize::from(count);
    let available = std::thread::available_parallelism().map_or(1, |available| available.get());
    assert!(
        count >= available,
        "{count} counted, and {available} available"
    );
    if cfg!(all(target_os = "linux", target_env = "gnu")) {
        let online = std::fs::read_to_string("/sys/devices/system/cpu/online").unwrap();
        let number = |text: &str| text.trim().parse::<usize>().unwrap();
        let online: usize = online
            .split(',')
            .map(|range| match range.split_once('-') {
                Some((first, last)) => number(last) - number(first) + 1,
                None => 1,
            })
            .sum();
        assert_eq!(count, online, "the processors online");
    }
}

#[test]
fn the_concurrency_is_the_processors() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping concurrency");
        return;
    };
    for profile in [
        PerformanceProfile::LowMemory,
        PerformanceProfile::HighPerformance,
        PerformanceProfile::Balanced,
        PerformanceProfile::Default,
    ] {
        let expected = default_concurrency(profile);
        assert_is_the_processors_of_the_machine(expected);
        let engine = DeviceDetectionOnPremiseEngineBuilder::new(&path)
            .performance_profile(profile)
            .build()
            .unwrap();
        assert_eq!(engine.concurrency(), expected, "{}", profile.as_str());
        assert_eq!(
            engine.hash_options().concurrency,
            Some(expected),
            "{}",
            profile.as_str()
        );
    }

    let named = DeviceDetectionOnPremiseEngineBuilder::new(&path)
        .performance_profile(PerformanceProfile::LowMemory)
        .concurrency(3)
        .build()
        .unwrap();
    assert_eq!(named.concurrency(), 3);
}

#[test]
fn a_named_concurrency_beyond_the_values_cache_loads() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping the concurrency");
        return;
    };
    // More than the whole square root, 22, of the Balanced values cache's
    // 500 entries.
    let engine = DeviceDetectionOnPremiseEngineBuilder::new(&path)
        .performance_profile(PerformanceProfile::Balanced)
        .concurrency(500)
        .build()
        .unwrap();
    assert_eq!(engine.concurrency(), 500);
}

#[test]
fn a_refresh_keeps_the_settings() {
    let Some(path) = data_file() else {
        eprintln!("no Hash data file found; skipping refresh");
        return;
    };
    let engine = DeviceDetectionOnPremiseEngineBuilder::new(&path)
        .performance_profile(PerformanceProfile::InMemory)
        .use_performance_graph(true)
        .use_predictive_graph(false)
        .allow_unmatched(true)
        .build()
        .unwrap();
    let options = engine.hash_options().clone();
    engine.refresh(None).expect("the data file loads again");
    assert_eq!(engine.hash_options(), &options);
    assert_eq!(detect(&engine, DESKTOP_USER_AGENT).0, "PERFORMANCE");
    assert_eq!(detect(&engine, "").4, Some(false));
}
