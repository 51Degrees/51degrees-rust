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

//! `fodid-client` is published on its own, so it has copies of two files here.
//! The copies must have the same code.

use std::path::Path;

/// The code and the unit tests of a file, without the text above them and the
/// ways the two crates name the same things. `None` where the file isn't
/// there, as in a published package.
fn code_of(file: &str) -> Option<String> {
    let file = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join(file);
    let text = std::fs::read_to_string(file).ok()?.replace("\r\n", "\n");
    let start = text
        .find("use std::borrow::Cow;")
        .expect("the first import");
    Some(
        text[start..]
            .replace("fiftyone_pipeline_core::", "crate::")
            .replace("pub(crate) fn license_keys", "pub fn license_keys"),
    )
}

#[test]
fn the_copies_of_redact_have_the_same_code() {
    if let Some(client) = code_of("fodid-client/src/redact.rs") {
        assert!(Some(client) == code_of("pipeline-core/src/redact.rs"));
    }
}

#[test]
fn the_copies_of_json_have_the_same_code() {
    let without_tests = |file| {
        let code = code_of(file)?;
        code.split_once("#[cfg(test)]")
            .map(|(code, _)| code.to_owned())
    };
    if let Some(client) = without_tests("fodid-client/src/json.rs") {
        assert!(Some(client) == without_tests("cloud-request-engine/src/json.rs"));
    }
}
