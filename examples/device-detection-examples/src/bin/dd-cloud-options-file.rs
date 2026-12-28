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

//! @page dd-cloud-options-file-example Options File (Device Detection, Cloud)
//!
//! Builds a cloud Device Detection pipeline from an options file, in the
//! shape of the `PipelineOptions` section of a .NET `appsettings.json` file,
//! rather than with the fluent builder the getting-started example uses.
//! See the descriptive block at the bottom of this file for the full
//! write-up.
//!
//! @snippet dd-cloud-options-file.rs example

use std::fmt::Write as _;
use std::path::PathBuf;
use std::sync::Arc;

use anyhow::{Context, Result};

use fiftyone_device_detection::configuration::{self, PipelineOptions};
use fiftyone_device_detection::{DeviceData, Evidence, Pipeline, PipelineBuilder, DEVICE_DATA_KEY};
use fiftyone_pipeline_core::configuration::ConfigValue;
use fiftyone_pipeline_engines::AspectPropertyValue;

/// The options file the example reads, beside this crate's manifest.
const OPTIONS_FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/options/dd-cloud-options.json");

/// The name the options file gives the cloud request engine's builder.
const CLOUD_REQUEST_ENGINE_BUILDER: &str = "CloudRequestEngineBuilder";

/// The build parameter that holds the resource key.
const RESOURCE_KEY_PARAMETER: &str = "ResourceKey";

/// The links the example's output ends with.
const FIND_OUT_MORE: &[(&str, &str)] = &[
    ("Device Detection", "https://51degrees.com/device-detection?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=find-out-more"),
    ("Pricing", "https://51degrees.com/pricing?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=find-out-more"),
    ("Documentation", "https://51degrees.com/documentation/index.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=find-out-more"),
];

/// Where to ask about the paid License Key a paid Resource Key needs.
const CONTACT_US_URL: &str = "https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=paid-resource-key";

/// Where to create a new Resource Key. A Resource Key's properties are chosen
/// when it is created and cannot be changed, so a missing property needs a new
/// key rather than a change to the one in use.
const CONFIGURE_URL: &str = "https://51degrees.com/configure?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=resource-key-required";

/// The properties the example shows for each detection.
const SHOWN_PROPERTIES: &[&str] = &["IsMobile", "HardwareVendor", "BrowserName", "PlatformName"];

/// The properties a free Resource Key returns. A shown property that is not one
/// of these needs a paid Resource Key, so a missing free property is not
/// flagged.
const FREE_PROPERTIES: &[&str] = &["IsMobile", "DeviceType"];

/// Options the example runs with. Keeping the inputs in one struct lets `main`
/// and the test feed the same `run` entry point.
pub struct ExampleOptions {
    /// The options file the pipeline is built from.
    pub options_file: PathBuf,
    /// The cloud resource key, which replaces the one the options file holds.
    pub resource_key: String,
}

// [example]
/// Run the cloud options file example.
///
/// Reads the options file, puts the resource key into the cloud request
/// engine's build parameters, and builds the pipeline from it with the
/// builders the Device Detection crate registers under their .NET names.
/// It then runs a desktop and a mobile User-Agent through the pipeline,
/// printing `IsMobile`, `HardwareVendor`, `BrowserName` and `PlatformName`
/// for each with explicit no-value handling. Finishes by naming the
/// properties the Resource Key does not return, with where to ask about a paid
/// key.
pub fn run(options: ExampleOptions) -> Result<()> {
    let text = std::fs::read_to_string(&options.options_file).with_context(|| {
        format!(
            "failed to read the options file {}",
            options.options_file.display()
        )
    })?;
    let mut pipeline_options =
        PipelineOptions::from_json(&text).context("failed to read the pipeline options")?;
    use_resource_key(&mut pipeline_options, &options.resource_key);

    // The registry holds the builders .NET's Device Detection package gives,
    // under .NET's names, so the options file names them as .NET does. The
    // cloud endpoint is left to the cloud request engine, which reads
    // _51DEGREES_CLOUD_ENDPOINT and defaults to the public cloud.
    let pipeline = PipelineBuilder::new()
        .build_from_configuration(&configuration::registry(), &pipeline_options)
        .context("failed to build the pipeline from the options file")?;

    for (label, pairs) in [
        (
            "Desktop User-Agent",
            examples_shared::evidence::desktop_user_agent_evidence(),
        ),
        (
            "Mobile User-Agent",
            examples_shared::evidence::mobile_user_agent_evidence(),
        ),
    ] {
        analyse_evidence(&pipeline, label, &pairs)?;
    }

    // The properties the cloud engine can return are those the Resource Key
    // grants, which it has read from the cloud by now. A free key does not
    // grant HardwareVendor.
    let available = examples_shared::element_properties(&pipeline, DEVICE_DATA_KEY.name());
    if let Some(message) = available.as_deref().and_then(paid_property_message) {
        println!("{message}");
    }
    Ok(())
}

/// Put `resource_key` into the cloud request engine's build parameters, in
/// place of the one the options file holds.
fn use_resource_key(options: &mut PipelineOptions, resource_key: &str) {
    for element in &mut options.elements {
        let is_cloud_request_engine = element
            .builder_name
            .as_deref()
            .is_some_and(|name| name.eq_ignore_ascii_case(CLOUD_REQUEST_ENGINE_BUILDER));
        if is_cloud_request_engine {
            element
                .build_parameters
                .retain(|(name, _)| !name.eq_ignore_ascii_case(RESOURCE_KEY_PARAMETER));
            element.build_parameters.push((
                RESOURCE_KEY_PARAMETER.to_owned(),
                ConfigValue::from(resource_key),
            ));
        }
    }
}
// [example]

/// The message naming the shown properties that need a paid Resource Key and
/// that `available`, the properties the Resource Key returns, does not hold,
/// with where to create a new key and where to ask about a paid one. `None`
/// when the key returns them all.
fn paid_property_message(available: &[String]) -> Option<String> {
    let missing =
        examples_shared::missing_paid_properties(SHOWN_PROPERTIES, FREE_PROPERTIES, available);
    examples_shared::paid_resource_key_message(&missing, CONFIGURE_URL, CONTACT_US_URL)
}

/// Process one evidence set and print the key device properties.
fn analyse_evidence(pipeline: &Arc<Pipeline>, label: &str, pairs: &[(&str, &str)]) -> Result<()> {
    let mut message = String::new();
    let _ = writeln!(message, "--- {label} ---");
    let _ = writeln!(message, "Input values:");
    for (key, value) in pairs {
        let _ = writeln!(message, "\t{key}: {value}");
    }

    let mut data = pipeline.create_flow_data_with(
        Evidence::builder()
            .add_all(pairs.iter().map(|(k, v)| (*k, *v)))
            .build(),
    );
    data.process().context("cloud pipeline processing failed")?;

    let _ = writeln!(message, "Results:");
    match data.get(DEVICE_DATA_KEY) {
        Some(device) => {
            output_value("Mobile Device", &device.is_mobile(), &mut message);
            output_value("Hardware Vendor", &device.hardware_vendor(), &mut message);
            output_value("Browser Name", &device.browser_name(), &mut message);
            output_value("Platform Name", &device.platform_name(), &mut message);
        }
        None => {
            let _ = writeln!(
                message,
                "\tNo device data was produced (the cloud request may have failed)."
            );
        }
    }
    let _ = writeln!(message);
    print!("{message}");
    Ok(())
}

/// Append one typed property to the output, or the reason it has no value.
fn output_value<T: std::fmt::Display>(
    name: &str,
    value: &AspectPropertyValue<T>,
    message: &mut String,
) {
    match value.value() {
        Ok(value) => {
            let _ = writeln!(message, "\t{name}: {value}");
        }
        Err(_) => {
            let reason = value.no_value_message().unwrap_or("No value");
            let _ = writeln!(message, "\t{name}: {reason}");
        }
    }
}

/// Read the resource key from the command line (first argument) or the
/// environment, then run the example. Without a key the example prints how to
/// get one and exits successfully, so an offline run is not a hard error.
fn main() -> Result<()> {
    let resource_key = std::env::args()
        .nth(1)
        .or_else(examples_shared::resource_key_from_env);

    let Some(resource_key) = resource_key else {
        eprintln!(
            "No resource key available. Set the _51DEGREES_RESOURCE_KEY environment \
             variable (or pass the key as the first argument). The 51Degrees cloud \
             service is accessed using a resource key, which you can create for free \
             at https://51degrees.com/configure?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=resource-key-required."
        );
        examples_shared::print_find_out_more(FIND_OUT_MORE, examples_shared::CLOUD_REPOSITORIES);
        return Ok(());
    };

    let result = run(ExampleOptions {
        options_file: PathBuf::from(OPTIONS_FILE),
        resource_key,
    });
    examples_shared::print_find_out_more(FIND_OUT_MORE, examples_shared::CLOUD_REPOSITORIES);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run the example end to end against the live cloud. Ignored by default
    /// so a plain `cargo test` stays green offline, and skipped when no
    /// resource key is set.
    #[test]
    #[ignore = "requires a live cloud resource key (set _51DEGREES_RESOURCE_KEY_BESPOKE)"]
    fn runs_against_the_cloud() {
        let Some(resource_key) = examples_shared::live_test_resource_key() else {
            eprintln!("skipping: no resource key set");
            return;
        };
        run(ExampleOptions {
            options_file: PathBuf::from(OPTIONS_FILE),
            resource_key,
        })
        .expect("the cloud options file example should complete");
    }

    /// A free key, which returns IsMobile but not HardwareVendor, BrowserName
    /// or PlatformName, is told to create a new Resource Key that includes them
    /// and where to ask about a paid one, because a Resource Key's properties
    /// cannot be changed once it is created. A key that returns every shown
    /// property gets no message.
    #[test]
    fn a_free_key_is_told_to_create_a_new_key_and_where_to_ask_about_a_paid_one() {
        let free = ["IsMobile"].map(String::from);
        assert_eq!(
            paid_property_message(&free),
            Some(format!(
                "The Resource Key in use does not return HardwareVendor, \
                 BrowserName and PlatformName. They need a paid Resource Key. A \
                 Resource Key's properties are chosen when it is created and \
                 cannot be changed, so create a new Resource Key that includes \
                 them at {CONFIGURE_URL}. A paid Resource Key needs a paid License \
                 Key. If you do not have one, contact us at {CONTACT_US_URL}"
            ))
        );
        let paid = ["IsMobile", "hardwarevendor", "browsername", "platformname"].map(String::from);
        assert_eq!(paid_property_message(&paid), None);
    }

    /// A shown property that needs a paid Resource Key is flagged even when a
    /// shorter list of paid properties would have left it out. Here the key
    /// returns HardwareVendor but not PlatformName, which is also paid.
    #[test]
    fn a_missing_paid_property_outside_a_shorter_list_is_still_flagged() {
        let available = ["IsMobile", "HardwareVendor", "BrowserName"].map(String::from);
        let message = paid_property_message(&available).expect("PlatformName needs a paid key");
        assert!(message.contains("does not return PlatformName."));
        assert!(message.contains(CONFIGURE_URL));
    }

    /// A missing free property gives no message. Here the key returns every
    /// paid property the example shows but not the free IsMobile.
    #[test]
    fn a_missing_free_property_is_not_flagged() {
        let available = ["HardwareVendor", "BrowserName", "PlatformName"].map(String::from);
        assert_eq!(paid_property_message(&available), None);
    }

    /// The options file names the cloud request engine and the Device
    /// Detection cloud engine, and its resource key is replaced by the one
    /// passed in.
    #[test]
    fn the_options_file_names_the_cloud_engines_and_its_key_is_replaced() {
        let text = std::fs::read_to_string(OPTIONS_FILE).expect("the options file");
        let mut options = PipelineOptions::from_json(&text).expect("the options");
        use_resource_key(&mut options, "the-key");

        let builders: Vec<Option<&str>> = options
            .elements
            .iter()
            .map(|element| element.builder_name.as_deref())
            .collect();
        assert_eq!(
            builders,
            [
                Some(CLOUD_REQUEST_ENGINE_BUILDER),
                Some("DeviceDetectionCloudEngineBuilder")
            ]
        );
        let keys: Vec<&ConfigValue> = options.elements[0]
            .build_parameters
            .iter()
            .filter(|(name, _)| name.eq_ignore_ascii_case(RESOURCE_KEY_PARAMETER))
            .map(|(_, value)| value)
            .collect();
        assert_eq!(
            keys,
            [&ConfigValue::from("the-key")],
            "one ResourceKey, the one passed in"
        );
    }
}

/*
 * @example dd-cloud-options-file.rs
 *
 * The device-detection cloud options file console example. It builds the same
 * kind of pipeline as dd-cloud-getting-started, but from an options file
 * rather than with the fluent builder.
 *
 * The options file, options/dd-cloud-options.json beside this crate's
 * manifest, has the shape of the PipelineOptions section of a .NET
 * appsettings.json file. It names the cloud request engine's builder,
 * CloudRequestEngineBuilder, with a resource key, then the Device Detection
 * cloud engine's builder, DeviceDetectionCloudEngineBuilder, and turns usage
 * sharing off. The example reads it with PipelineOptions::from_json, puts the
 * resource key it was given into the cloud request engine's build parameters,
 * and builds the pipeline with PipelineBuilder::build_from_configuration and
 * the registry the Device Detection crate gives, which holds its builders
 * under their .NET names.
 *
 * For a desktop and a mobile User-Agent the example reads IsMobile,
 * HardwareVendor, BrowserName and PlatformName. HardwareVendor, BrowserName
 * and PlatformName are returned only with a paid Resource Key, so when the key
 * in use does not grant one of them the example says so once, with a link to
 * contact 51Degrees about a paid key.
 *
 * The resource key is read from the first command-line argument or the
 * `_51DEGREES_RESOURCE_KEY` environment variable. Without one the example
 * says how to create a key, prints its "Find out more" section and exits
 * successfully. Create a free key, or a paid key with the full property set,
 * at https://51degrees.com/configure?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-device-detection-examples-src-bin-dd-cloud-options-file.rs&utm_term=dd-cloud-options-file.
 */
