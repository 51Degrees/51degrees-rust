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

//! The texts of a log entry about a request, as the elements of the pipeline
//! let them be written.
//!
//! A directory is fetched on a thread of its own, which has no flow data and
//! can outlast the request, so the fetch is given the request's evidence.

use std::sync::{Arc, Weak};

use fiftyone_pipeline_core::redact::HIDDEN;
use fiftyone_pipeline_core::{Evidence, FlowData, Pipeline};

/// What the pipeline's elements need of a request to say how a text about it
/// is written, once its flow data is out of reach.
pub(crate) struct RequestText {
    /// Not a strong reference, so a fetch never keeps a pipeline alive.
    pipeline: Weak<Pipeline>,
    evidence: Evidence,
    /// The evidence the request came with, where an element has changed it.
    supplied: Option<Evidence>,
}

impl RequestText {
    pub(crate) fn new(data: &FlowData) -> Self {
        let (evidence, supplied) = (data.evidence(), data.supplied_evidence());
        RequestText {
            pipeline: Arc::downgrade(data.pipeline()),
            evidence: evidence.clone(),
            supplied: (!std::ptr::eq(evidence, supplied)).then(|| supplied.clone()),
        }
    }

    /// `text` as [`FlowData::error_log_text`] gives it, or [`HIDDEN`] alone
    /// where the pipeline is gone, or where the evidence the request came with
    /// gives another text than the evidence it has now.
    pub(crate) fn written(&self, text: &str) -> String {
        let Some(pipeline) = self.pipeline.upgrade() else {
            return HIDDEN.to_owned();
        };
        let with = |evidence: &Evidence| {
            pipeline
                .create_flow_data_with(evidence.clone())
                .error_log_text(&text)
        };
        let written = with(&self.evidence);
        match &self.supplied {
            Some(supplied) if with(supplied) != written => HIDDEN.to_owned(),
            _ => written,
        }
    }
}
