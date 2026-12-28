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

//! @page dd-onprem-performance-example Performance (Device Detection, On-premise)
//!
//! On-premise performance-benchmark console example. See the descriptive block
//! at the bottom of this file for the full write-up.
//!
//! @snippet dd-onprem-performance.rs example

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use serde::Deserialize;

use fiftyone_device_detection::{
    DeviceData, DeviceDetectionPipelineBuilder, Evidence, PerformanceProfile, Pipeline,
    DEVICE_DATA_KEY,
};

use device_detection_examples::ENTERPRISE_PROPERTIES;

/// The relative path to the YAML evidence file in the data repository inside
/// the `cxx` submodule, used when no evidence path is supplied.
const EVIDENCE_RELATIVE_PATH: &str = "cxx/data/device-detection/20000 Evidence Records.yml";

/// The evidence key of the User-Agent in an evidence record.
const USER_AGENT_EVIDENCE_KEY: &str = "header.user-agent";

/// Where to ask about a copy of the Enterprise data file.
const CONTACT_US_URL: &str = "https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=enterprise-data-file";

/// The links the example's output ends with.
const FIND_OUT_MORE: &[(&str, &str)] = &[
    ("Device Detection", "https://51degrees.com/device-detection?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=find-out-more"),
    ("Pricing", "https://51degrees.com/pricing?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=find-out-more"),
    ("Documentation", "https://51degrees.com/documentation/index.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=find-out-more"),
];

/// Options the example runs with, so `main` and the test share one entry point.
pub struct ExampleOptions {
    /// The path to the on-premise Hash data file the engine loads.
    pub data_file: PathBuf,
    /// The path to the YAML evidence file the User-Agents are read from.
    pub evidence_file: PathBuf,
    /// How many worker threads run detections in parallel.
    pub thread_count: usize,
    /// How many times to cycle the loaded User-Agent list per thread. A larger
    /// multiplier gives a steadier throughput figure.
    pub passes: usize,
    /// The maximum number of User-Agents to load from the file. The bundled file
    /// holds 20,000; the test caps this so it stays fast.
    pub max_user_agents: usize,
    /// Where to write the results JSON the nightly performance graphs read, if
    /// anywhere. CI passes `--json-output <path>`; an interactive run leaves it
    /// unset and only reads the printed figures.
    pub json_output: Option<PathBuf>,
}

/// The outcome of one benchmark run.
struct BenchmarkResult {
    /// The total number of detections performed.
    detections: u64,
    /// How many were detected as mobile, read to keep the optimizer honest.
    mobile: u64,
    /// The wall-clock time the timed phase took.
    elapsed: Duration,
}

impl BenchmarkResult {
    /// Detections per second across the timed phase, the headline throughput.
    fn detections_per_second(&self) -> f64 {
        let seconds = self.elapsed.as_secs_f64();
        if seconds > 0.0 {
            self.detections as f64 / seconds
        } else {
            0.0
        }
    }

    /// Mean real time per detection, in milliseconds.
    fn millisecs_per_detection(&self) -> f64 {
        if self.detections > 0 {
            self.elapsed.as_secs_f64() * 1000.0 / self.detections as f64
        } else {
            0.0
        }
    }
}

// [example]
/// Run the on-premise performance benchmark.
///
/// Loads a list of User-Agents, builds a single on-premise pipeline that requests
/// only `IsMobile` (the fastest realistic configuration), warms it up, then runs
/// many detections across several threads and reports detections per second.
/// It ends by saying which Enterprise properties the data file does not carry,
/// with where to ask about a copy, and the "Find out more" links.
pub fn run(options: ExampleOptions) -> Result<()> {
    // Load the User-Agents to benchmark against.
    let user_agents = load_user_agents(&options.evidence_file, options.max_user_agents)?;
    if user_agents.is_empty() {
        anyhow::bail!(
            "no User-Agents were loaded from '{}'",
            options.evidence_file.display()
        );
    }
    println!(
        "Loaded {} User-Agent(s) from '{}'.",
        user_agents.len(),
        options.evidence_file.display()
    );

    // Build the benchmark pipeline. Requesting a single property keeps detection
    // as fast as possible, which is what a throughput benchmark wants to measure.
    // Usage sharing is off because this is a console example. In normal
    // operation leave it on, which is the builder's default.
    // The InMemory profile loads the whole data set into memory for the fastest
    // detections. See the performance options documentation at the bottom for the
    // trade-offs between the profiles.
    let pipeline = build_benchmark_pipeline(&options.data_file, PerformanceProfile::InMemory)?;
    device_detection_examples::print_data_file_warnings(
        &options.data_file,
        PerformanceProfile::InMemory,
    )?;

    // A warm-up pass primes the data set and the caches so the first detections
    // do not skew the timed figures.
    println!("Warming up ...");
    let _ = benchmark(&pipeline, &user_agents, options.thread_count, 1)?;

    println!(
        "Running {} pass(es) of {} detection(s) across {} thread(s) ...",
        options.passes,
        user_agents.len(),
        options.thread_count
    );
    let result = benchmark(
        &pipeline,
        &user_agents,
        options.thread_count,
        options.passes,
    )?;

    report(&result, options.thread_count);

    // The nightly performance graphs read this file. The example writes it
    // itself so the figure does not depend on the wording or number formatting
    // of the printed report above, which is free to change.
    if let Some(json_output) = &options.json_output {
        let results = examples_shared::PerformanceResults::new()
            .higher_is_better("DetectionsPerSecond", result.detections_per_second())
            .lower_is_better("AvgMillisecsPerDetection", result.millisecs_per_detection());
        results.write_to(json_output).with_context(|| {
            format!(
                "failed to write the performance results to '{}'",
                json_output.display()
            )
        })?;
        println!("Wrote performance results to '{}'.", json_output.display());
    }

    // This benchmark uses PerformanceProfile::InMemory. The other profiles
    // (HighPerformance, Balanced, Default, LowMemory) trade memory, load time and
    // detection speed differently. The performance options documentation explains
    // each one:
    // https://51degrees.com/documentation/_device_detection__features__performance_options.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=performance-options
    //
    // Requesting fewer properties (ideally from one component) also speeds
    // detection. This benchmark already requests only IsMobile. See the
    // match-metrics example for that effect in isolation.

    // The benchmark's engine asks only for IsMobile, so the data file's own
    // properties are read from a second engine to say which Enterprise
    // properties it carries.
    let available = device_detection_examples::data_file_properties(&options.data_file)?;
    println!();
    println!("--- Enterprise properties ---");
    for name in ENTERPRISE_PROPERTIES {
        let state = if examples_shared::is_available(name, &available) {
            "in this data file"
        } else {
            examples_shared::NEEDS_ENTERPRISE_DATA_FILE
        };
        println!("\t{name:<22}: {state}");
    }
    let missing = examples_shared::missing_properties(ENTERPRISE_PROPERTIES, &available);
    if let Some(message) = examples_shared::enterprise_data_file_message(&missing, CONTACT_US_URL) {
        println!();
        println!("{message}");
    }

    examples_shared::print_find_out_more(FIND_OUT_MORE, examples_shared::ON_PREMISE_REPOSITORIES);
    Ok(())
}
// [example]

/// Build the pipeline used for the benchmark: a single requested property and the
/// supplied performance profile.
fn build_benchmark_pipeline(
    data_file: &PathBuf,
    profile: PerformanceProfile,
) -> Result<Arc<Pipeline>> {
    DeviceDetectionPipelineBuilder::on_premise(data_file)
        .performance_profile(profile)
        // Request only IsMobile so detection resolves a single component, the
        // fastest realistic configuration for a throughput benchmark.
        .property("IsMobile")
        .share_usage(false)
        // Off so no licence key is needed.
        .auto_update(false)
        .build()
        .context("failed to build the benchmark pipeline")
}

/// Run the benchmark: split the User-Agents across `thread_count` worker threads,
/// each running `passes` cycles over its slice, and accumulate the totals.
fn benchmark(
    pipeline: &Arc<Pipeline>,
    user_agents: &[String],
    thread_count: usize,
    passes: usize,
) -> Result<BenchmarkResult> {
    let threads = thread_count.max(1);
    let detections = Arc::new(AtomicU64::new(0));
    let mobile = Arc::new(AtomicU64::new(0));
    let user_agents: Arc<[String]> = Arc::from(user_agents.to_vec());

    let start = Instant::now();
    std::thread::scope(|scope| {
        for thread_index in 0..threads {
            let pipeline = Arc::clone(pipeline);
            let user_agents = Arc::clone(&user_agents);
            let detections = Arc::clone(&detections);
            let mobile = Arc::clone(&mobile);
            scope.spawn(move || {
                // Each thread processes the User-Agents whose index falls in its
                // stripe, so the work is shared without any per-item locking.
                let mut local_detections = 0u64;
                let mut local_mobile = 0u64;
                for _ in 0..passes {
                    for ua in user_agents.iter().skip(thread_index).step_by(threads) {
                        let mut data = pipeline.create_flow_data_with(
                            Evidence::builder()
                                .add("header.user-agent", ua.clone())
                                .build(),
                        );
                        // Ignore per-detection errors so one odd record cannot
                        // abort the whole benchmark; the count still reflects the
                        // attempts made.
                        if data.process().is_ok() {
                            local_detections += 1;
                            if let Some(device) = data.get(DEVICE_DATA_KEY) {
                                if device.is_mobile().as_option().copied().unwrap_or(false) {
                                    local_mobile += 1;
                                }
                            }
                        }
                    }
                }
                detections.fetch_add(local_detections, Ordering::Relaxed);
                mobile.fetch_add(local_mobile, Ordering::Relaxed);
            });
        }
    });
    let elapsed = start.elapsed();

    Ok(BenchmarkResult {
        detections: detections.load(Ordering::Relaxed),
        mobile: mobile.load(Ordering::Relaxed),
        elapsed,
    })
}

/// Print the benchmark figures: total detections, elapsed time, detections per
/// second and the average time per detection.
fn report(result: &BenchmarkResult, thread_count: usize) {
    let seconds = result.elapsed.as_secs_f64();
    let per_second = result.detections_per_second();
    let ms_per_detection = result.millisecs_per_detection();

    println!("--- Benchmark results ---");
    println!("\tThreads               : {}", thread_count.max(1));
    println!("\tDetections            : {}", result.detections);
    println!("\tOf which mobile       : {}", result.mobile);
    println!("\tElapsed               : {:.3} s", seconds);
    println!("\tDetections per second : {per_second:.0}");
    println!("\tMillisecs per detection (real time): {ms_per_detection:.6}");
}

/// Load up to `max` User-Agents from a YAML evidence file.
fn load_user_agents(path: &PathBuf, max: usize) -> Result<Vec<String>> {
    let yaml = std::fs::read_to_string(path)
        .with_context(|| format!("failed to read the evidence file '{}'", path.display()))?;
    user_agents_in(&yaml, max)
        .with_context(|| format!("failed to read the evidence in '{}'", path.display()))
}

/// The User-Agent of each of the first `max` records that has one, from a
/// multi-document YAML evidence stream, as "20000 Evidence Records.yml" is.
///
/// Each document is a map of evidence key to value. The benchmark gives each
/// detection one User-Agent, so the other evidence of a record is left out
/// and a record with no User-Agent is passed over.
fn user_agents_in(yaml: &str, max: usize) -> Result<Vec<String>> {
    let mut user_agents = Vec::new();
    for document in serde_norway::Deserializer::from_str(yaml) {
        if user_agents.len() >= max {
            break;
        }
        // A document that holds no map, as the end of the stream can, has no
        // evidence.
        let record = Option::<BTreeMap<String, serde_norway::Value>>::deserialize(document)
            .context("a YAML evidence document was not a map")?
            .unwrap_or_default();
        if let Some(serde_norway::Value::String(user_agent)) = record.get(USER_AGENT_EVIDENCE_KEY) {
            let user_agent = user_agent.trim();
            if !user_agent.is_empty() {
                user_agents.push(user_agent.to_owned());
            }
        }
    }
    Ok(user_agents)
}

/// Locate the evidence file, walking up the tree so it resolves from an IDE,
/// the crate directory or CI, and downloading it when it is missing.
fn default_evidence_file() -> Option<PathBuf> {
    examples_shared::find_data_file(EVIDENCE_RELATIVE_PATH)
}

/// Resolve the data and evidence files then run the benchmark. The data and
/// evidence files use the usual fallbacks. With either missing the example
/// fails, after the resolver has printed the command that gets the file.
fn main() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let json_output = examples_shared::json_output_path(&arguments);
    let mut positional = positional_arguments(&arguments).into_iter();
    let data_file = positional
        .next()
        .map(PathBuf::from)
        .or_else(examples_shared::dd_data_path);
    let evidence_file = positional
        .next()
        .map(PathBuf::from)
        .or_else(default_evidence_file);

    let (Some(data_file), Some(evidence_file)) = (data_file, evidence_file) else {
        anyhow::bail!(
            "Missing the data file or the User-Agent file. Set _51DEGREES_DD_PATH, or \
             pass the data-file and User-Agent-file paths as the first two arguments."
        );
    };

    run(ExampleOptions {
        data_file,
        evidence_file,
        // Default to the available parallelism, falling back to four threads.
        thread_count: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(4),
        // Two passes over 20,000 User-Agents is a steady, quick benchmark.
        passes: 2,
        max_user_agents: 20_000,
        json_output,
    })
}

/// The arguments that are not the `--json-output` flag or its value, so the
/// data-file and User-Agent-file positions keep working whether or not CI asks
/// for a results file.
fn positional_arguments(arguments: &[String]) -> Vec<String> {
    let mut positional = Vec::new();
    let mut remaining = arguments.iter();
    while let Some(argument) = remaining.next() {
        if argument == examples_shared::JSON_OUTPUT_FLAG {
            // Consume the path that follows the flag.
            let _ = remaining.next();
        } else if !argument.starts_with("--") {
            positional.push(argument.clone());
        }
    }
    positional
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_agents_are_read_from_yaml_evidence() {
        let yaml = "---\n\
            header.user-agent: First Agent/1.0\n\
            header.sec-ch-ua-mobile: ?0\n\
            ---\n\
            header.sec-ch-ua-mobile: ?1\n\
            ---\n\
            header.user-agent: 'Second Agent/2.0'\n\
            ---\n\
            header.user-agent: Third Agent/3.0\n";
        assert_eq!(
            user_agents_in(yaml, 20).unwrap(),
            vec!["First Agent/1.0", "Second Agent/2.0", "Third Agent/3.0"]
        );
        // No more than asked for.
        assert_eq!(user_agents_in(yaml, 2).unwrap().len(), 2);
        assert!(user_agents_in("", 20).unwrap().is_empty());
    }

    /// Run a tiny benchmark against the Lite Hash file, skipping when an input is
    /// missing. The detection counts and timing are exercised end to end; the
    /// loop is kept small so the test stays fast.
    #[test]
    fn runs_against_the_lite_data_file() {
        let Some(data_file) = examples_shared::dd_data_path() else {
            eprintln!("skipping: no on-premise data file found (set _51DEGREES_DD_PATH)");
            return;
        };
        let Some(evidence_file) = default_evidence_file() else {
            eprintln!("skipping: bundled User-Agent file not found");
            return;
        };
        run(ExampleOptions {
            data_file: data_file.clone(),
            evidence_file,
            // Two threads with a small slice keeps the test quick while still
            // exercising the multi-threaded path.
            thread_count: 2,
            passes: 1,
            max_user_agents: 200,
            json_output: None,
        })
        .expect("the on-premise performance example should complete");

        // The Lite file carries none of the Enterprise properties, so the run
        // names them all with the contact link. _51DEGREES_DD_PATH can name
        // another file.
        if data_file.ends_with(examples_shared::DD_LITE_RELATIVE_PATH) {
            let available = device_detection_examples::data_file_properties(&data_file)
                .expect("the data file opens");
            assert_eq!(
                examples_shared::missing_properties(ENTERPRISE_PROPERTIES, &available),
                ENTERPRISE_PROPERTIES
            );
        }
    }

    /// The results file CI publishes must be written in the shared schema, with
    /// the throughput metric the performance graph is keyed on.
    #[test]
    fn writes_the_results_json_when_asked() {
        let Some(data_file) = examples_shared::dd_data_path() else {
            eprintln!("skipping: no on-premise data file found (set _51DEGREES_DD_PATH)");
            return;
        };
        let Some(evidence_file) = default_evidence_file() else {
            eprintln!("skipping: bundled User-Agent file not found");
            return;
        };
        let folder = std::env::temp_dir().join(format!(
            "dd-onprem-performance-results-{}",
            std::process::id()
        ));
        let json_output = folder.join("results.json");

        run(ExampleOptions {
            data_file,
            evidence_file,
            thread_count: 2,
            passes: 1,
            max_user_agents: 200,
            json_output: Some(json_output.clone()),
        })
        .expect("the on-premise performance example should complete");

        let written =
            std::fs::read_to_string(&json_output).expect("the results file should be written");
        let parsed: serde_json::Value =
            serde_json::from_str(&written).expect("the results file should be valid JSON");
        assert!(
            parsed["HigherIsBetter"]["DetectionsPerSecond"].is_number(),
            "the results file should carry the graph metric, got: {written}"
        );
        let _ = std::fs::remove_dir_all(folder);
    }

    /// The flag and its value must not be mistaken for the data-file and
    /// User-Agent-file positions.
    #[test]
    fn the_results_flag_is_not_treated_as_a_positional() {
        let arguments = vec![
            "data.hash".to_owned(),
            "--json-output".to_owned(),
            "results.json".to_owned(),
            "evidence.yml".to_owned(),
        ];
        assert_eq!(
            positional_arguments(&arguments),
            vec!["data.hash", "evidence.yml"]
        );
    }
}

/*
 * @example dd-onprem-performance.rs
 *
 * The device-detection on-premise performance-benchmark console example. It
 * measures a "clock-time" detection throughput.
 *
 * The example loads a list of User-Agents (from the "20000 Evidence Records.yml"
 * file, the User-Agent of each record), builds a single on-premise pipeline configured for speed, warms
 * it up, then runs many detections in parallel across several worker threads and
 * reports the detections-per-second throughput plus the average real-time per
 * detection.
 *
 * The benchmark pipeline is built with two deliberate choices that maximise
 * throughput:
 *
 * - The `InMemory` performance profile, which loads the whole data set into
 *   memory for the fastest detections.
 * - A single requested property (`IsMobile`), so detection resolves only one
 *   component. Requesting fewer properties, ideally from a single component,
 *   reduces detection time.
 *
 * It is important to understand the trade-offs between performance, memory usage
 * and accuracy that the pipeline configuration makes available. The alternative
 * performance profiles are listed in a comment in the example body so they can be
 * swapped in to compare:
 *
 * - InMemory        - loads the file fully into memory, fastest detections.
 * - HighPerformance - what detection walks and the requested properties'
 *                     values in memory, the file kept open for the rest.
 * - Balanced        - a balance of speed and memory.
 * - Default         - the engine's default balance.
 * - LowMemory       - streams data from disk on demand, least memory, slower.
 *
 * Each thread processes a disjoint stripe of the User-Agent list (every
 * Nth entry) so the work is shared with no per-item locking, and the per-thread
 * counts are accumulated atomically. A property is read on each detection so the
 * optimizer cannot elide the work being measured. Per-detection errors are
 * ignored so a single odd record cannot abort the run.
 *
 * Usage sharing is turned off with `.share_usage(false)`, because this is a
 * console example. In normal operation leave it on, which is the builder's
 * default, so 51Degrees receives evidence that improves detection.
 *
 * After the benchmark the example lists the properties only the Enterprise
 * data file carries (HardwareVendor, HardwareModel, DeviceType, PriceBand and
 * ScreenInchesDiagonal), saying for each whether the data file in use carries
 * it, read from the data file's own properties. With the free Lite file each
 * "needs the Enterprise data file", and the run ends by naming them with a
 * link to contact 51Degrees about a copy, then a "Find out more" section.
 *
 * The data and User-Agent files are read from the first two command-line
 * arguments, the `_51DEGREES_DD_PATH` environment variable, or the files in the
 * data repository inside the cxx submodule, which the example downloads when
 * they are missing. For more on adjusting performance see
 * https://51degrees.com/documentation/_device_detection__features__performance_options.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-onprem-performance.rs&utm_term=dd-onprem-performance
 * and the hash data-set production documentation.
 */
