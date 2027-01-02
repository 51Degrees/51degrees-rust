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

//! The Human Confidence class library: redeems a sealed Human Confidence
//! result outside a Pipeline, as [`DidClient::redeem`](crate::DidClient::redeem)
//! redeems a sealed creator context result.
//!
//! The rules are those of
//! [The Human Confidence class library](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/features/human-confidence.md#the-human-confidence-class-library).

use std::sync::Arc;

use chrono::{DateTime, Utc};

use crate::client::{
    default_transport, normalise_endpoint, read_endpoint_variable, read_errors, redacted,
    redeemed_body, send_request, unexpected,
};
use crate::error::{Error, Result};
use crate::http::{DidHttpClient, HttpMethod};
use crate::key::parse_utc;
use crate::outcome::{read_string, HumanConfidence, RedemptionOutcome};

/// The route under the cloud endpoint a sealed Human Confidence result is
/// redeemed at.
const REDEEM_ROUTE: &str = "hc/redeem";

/// How [`HumanConfidence`] was worked out, as a sealed result that redeemed
/// carries it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum HumanConfidenceSource {
    /// From the request alone.
    Passive,
    /// The browser also ran the 51Degrees browser tests.
    Active,
}

impl HumanConfidenceSource {
    /// Maps the cloud's `humanConfidenceSource` string, or `None` for
    /// anything other than exactly `Passive` or `Active`.
    pub fn from_cloud(value: Option<&str>) -> Option<Self> {
        match value? {
            "Passive" => Some(Self::Passive),
            "Active" => Some(Self::Active),
            _ => None,
        }
    }

    /// The word the cloud uses for this source.
    pub fn as_cloud(self) -> &'static str {
        match self {
            Self::Passive => "Passive",
            Self::Active => "Active",
        }
    }
}

/// Redeems a sealed Human Confidence result against the cloud, outside a
/// Pipeline. Start from [`HumanConfidenceClient::builder`].
///
/// A server whose page carried a sealed result to it, and which does not
/// process the request through a Pipeline, redeems it here with the
/// account's license key and the transaction it gave the page. Through a
/// Pipeline the Cloud Request Engine redeems it instead, and the consumer
/// reads the two Properties.
///
/// [`HumanConfidenceClient::redeem`] makes one POST to `hc/redeem` under the
/// endpoint, with the sealed result, the transaction and the license key in
/// the form body and nothing in the URL, and never repeats it, because a
/// sealed result redeems once. It never writes the sealed result, the
/// license key or the transaction to an error message.
pub struct HumanConfidenceClient {
    http: Arc<dyn DidHttpClient>,
    license_key: String,
    /// The license key, kept so an error on the way out can have it taken
    /// out by value.
    secrets: Vec<String>,
    endpoint: String,
}

impl std::fmt::Debug for HumanConfidenceClient {
    /// Names the endpoint, and never the license key.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HumanConfidenceClient")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

/// Builds a [`HumanConfidenceClient`]. Start from
/// [`HumanConfidenceClient::builder`].
pub struct HumanConfidenceClientBuilder {
    license_key: String,
    endpoint: Option<String>,
    http: Option<Arc<dyn DidHttpClient>>,
}

impl HumanConfidenceClientBuilder {
    /// The API base including `/api/v4/`. When not given,
    /// [`CLOUD_ENDPOINT_VARIABLE`](crate::CLOUD_ENDPOINT_VARIABLE) is read,
    /// and when it is unset [`DEFAULT_ENDPOINT`](crate::DEFAULT_ENDPOINT) is
    /// used, as for [`DidClientBuilder::endpoint`](crate::DidClientBuilder::endpoint).
    pub fn endpoint(mut self, endpoint: impl Into<String>) -> Self {
        self.endpoint = Some(endpoint.into());
        self
    }

    /// The transport to send through, as for
    /// [`DidClientBuilder::http_client`](crate::DidClientBuilder::http_client).
    /// Without the `reqwest-client` feature this is required.
    pub fn http_client(mut self, http: Arc<dyn DidHttpClient>) -> Self {
        self.http = Some(http);
        self
    }

    /// Builds the client.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when the license key is blank, the
    /// endpoint is not an absolute URL, or no transport was given and the
    /// crate was built without the `reqwest-client` feature.
    pub fn build(self) -> Result<HumanConfidenceClient> {
        if self.license_key.trim().is_empty() {
            return Err(Error::InvalidArgument(
                "a license key is required".to_string(),
            ));
        }
        let endpoint = normalise_endpoint(self.endpoint.or_else(read_endpoint_variable))?;
        let http = match self.http {
            Some(http) => http,
            None => default_transport()?,
        };
        Ok(HumanConfidenceClient {
            http,
            secrets: crate::redact::license_keys(&self.license_key),
            license_key: self.license_key,
            endpoint,
        })
    }
}

impl HumanConfidenceClient {
    /// Starts building a client for the license key, which stays on the
    /// server and is only ever sent in a request body.
    pub fn builder(license_key: impl Into<String>) -> HumanConfidenceClientBuilder {
        HumanConfidenceClientBuilder {
            license_key: license_key.into(),
            endpoint: None,
            http: None,
        }
    }

    /// The API base every request is built on, ending in one slash.
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }

    /// Redeems a sealed Human Confidence result with one POST to
    /// `hc/redeem`, sending `sealed_result` exactly as the page gave it as
    /// `sealedResult`, `transaction` as given, or empty where the page was
    /// given none, and the license key as `license`, all in the form body.
    ///
    /// [`HumanConfidenceRedeemResult::outcome`] says what happened. A 503 is
    /// [`RedemptionOutcome::Unconfirmed`], whatever its body holds. The call
    /// is never repeated, because a sealed result redeems once.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] with the cloud's message when the cloud
    /// answered 400, [`Error::Transport`] when the request did not complete,
    /// and [`Error::UnexpectedStatus`] for any other status, a redirect
    /// included. The license key is left out of each, and so are the sealed
    /// result and the transaction, apart from a match that overlaps the
    /// license key, the value of a `license` parameter or a run of 12 or more
    /// `*`, where only the key, the value or the run is.
    pub async fn redeem(
        &self,
        sealed_result: &str,
        transaction: Option<&str>,
    ) -> Result<HumanConfidenceRedeemResult> {
        let transaction = transaction.unwrap_or_default();
        let form = vec![
            ("sealedResult".to_string(), sealed_result.to_string()),
            ("transaction".to_string(), transaction.to_string()),
            ("license".to_string(), self.license_key.clone()),
        ];
        let url = format!("{}{REDEEM_ROUTE}", self.endpoint);
        let hidden = [sealed_result, transaction];
        let response = send_request(
            self.http.as_ref(),
            &self.secrets,
            HttpMethod::Post,
            url,
            Vec::new(),
            form,
            &hidden,
        )
        .await?;
        match response.status {
            200 | 503 => Ok(HumanConfidenceRedeemResult::from_response(
                response.status,
                &redeemed_body(&self.secrets, &response.body, &hidden),
            )),
            400 => Err(Error::InvalidArgument(redacted(
                &self.secrets,
                &read_errors(&response.body).unwrap_or_else(|| response.body.clone()),
                &hidden,
            ))),
            _ => Err(unexpected(&self.secrets, REDEEM_ROUTE, &response, &hidden)),
        }
    }
}

/// The typed answer from `hc/redeem`, built by
/// [`HumanConfidenceClient::redeem`].
///
/// [`HumanConfidenceRedeemResult::outcome`] says what happened, with the
/// same values as [`RedeemResult::outcome`](crate::RedeemResult::outcome).
/// [`HumanConfidenceRedeemResult::human_confidence`] is `Medium` wherever
/// the outcome is not [`RedemptionOutcome::Success`], and
/// [`HumanConfidenceRedeemResult::human_confidence_source`] has a value only
/// on a success.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HumanConfidenceRedeemResult {
    outcome: RedemptionOutcome,
    status_value: Option<String>,
    human_confidence: HumanConfidence,
    human_confidence_source: Option<HumanConfidenceSource>,
    verified_at: Option<DateTime<Utc>>,
    seconds_since_verified: Option<i64>,
    status: u16,
    body: String,
}

impl HumanConfidenceRedeemResult {
    /// Builds a result from an `hc/redeem` response.
    ///
    /// A 503 is [`RedemptionOutcome::Unconfirmed`] whatever the body says,
    /// and nothing else is read from it. Otherwise the body is read as a
    /// JSON object, and one that is not, or that holds no `status` string,
    /// is [`RedemptionOutcome::Unreadable`]. A `status` of `success` is
    /// read as [`RedemptionOutcome::Success`] only where `humanConfidence`
    /// is `High`, `Medium` or `Low` and `humanConfidenceSource` is `Passive`
    /// or `Active`, and as [`RedemptionOutcome::Unreadable`] otherwise, so
    /// an answer this client can't read never reads as a success.
    pub fn from_response(status: u16, body: &str) -> Self {
        let mut result = Self {
            outcome: RedemptionOutcome::Unreadable,
            status_value: None,
            human_confidence: HumanConfidence::Medium,
            human_confidence_source: None,
            verified_at: None,
            seconds_since_verified: None,
            status,
            body: body.to_owned(),
        };
        if status == 503 {
            result.outcome = RedemptionOutcome::Unconfirmed;
            result.status_value = Some(RedemptionOutcome::Unconfirmed.as_cloud().to_owned());
            return result;
        }
        let value: Option<serde_json::Value> = serde_json::from_str(body).ok();
        let Some(root) = value.as_ref().and_then(serde_json::Value::as_object) else {
            return result;
        };
        let Some(word) = read_string(root, "status") else {
            return result;
        };
        result.status_value = Some(word.to_owned());
        result.verified_at = read_string(root, "verifiedAt").and_then(|v| parse_utc(v).ok());
        result.seconds_since_verified = root.get("secondsSinceVerified").and_then(|v| v.as_i64());
        result.outcome = RedemptionOutcome::from_cloud(Some(word));
        if result.outcome != RedemptionOutcome::Success {
            return result;
        }
        let value = match read_string(root, "humanConfidence") {
            Some("High") => Some(HumanConfidence::High),
            Some("Medium") => Some(HumanConfidence::Medium),
            Some("Low") => Some(HumanConfidence::Low),
            _ => None,
        };
        let source = HumanConfidenceSource::from_cloud(read_string(root, "humanConfidenceSource"));
        match (value, source) {
            (Some(value), Some(source)) => {
                result.human_confidence = value;
                result.human_confidence_source = Some(source);
            }
            _ => result.outcome = RedemptionOutcome::Unreadable,
        }
        result
    }

    /// What happened at redemption, mapped from the `status` string, with
    /// the values [`RedemptionOutcome`] gives.
    pub fn outcome(&self) -> RedemptionOutcome {
        self.outcome
    }

    /// The `status` string exactly as the cloud sent it, or `None` when the
    /// body carried none. On a 503 it is `unconfirmed`, whatever the body
    /// says.
    pub fn status_value(&self) -> Option<&str> {
        self.status_value.as_deref()
    }

    /// The `HumanConfidence` Value, `High`, `Medium` or `Low`, from
    /// `humanConfidence` on a success, and [`HumanConfidence::Medium`]
    /// wherever the outcome is not [`RedemptionOutcome::Success`]. Never
    /// [`HumanConfidence::Absent`].
    pub fn human_confidence(&self) -> HumanConfidence {
        self.human_confidence
    }

    /// The `HumanConfidenceSource`, `Passive` or `Active`, from
    /// `humanConfidenceSource` where the outcome is
    /// [`RedemptionOutcome::Success`], and `None` otherwise.
    pub fn human_confidence_source(&self) -> Option<HumanConfidenceSource> {
        self.human_confidence_source
    }

    /// When the browser tests' result was sealed, UTC, where the answer
    /// says.
    pub fn verified_at(&self) -> Option<DateTime<Utc>> {
        self.verified_at
    }

    /// How long before this redemption the result was sealed, in whole
    /// seconds by the cloud's clock, where the answer says.
    pub fn seconds_since_verified(&self) -> Option<i64> {
        self.seconds_since_verified
    }

    /// The HTTP status the cloud answered with, 503 for
    /// [`RedemptionOutcome::Unconfirmed`] and 200 for every other outcome.
    pub fn status(&self) -> u16 {
        self.status
    }

    /// The response body as received, with the license key left out where
    /// [`HumanConfidenceClient::redeem`] made the call. The sealed result and
    /// the transaction are left out of each null reason in it.
    pub fn body(&self) -> &str {
        &self.body
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_outcome_is_read_from_status() {
        for (status, word, outcome) in [
            (200, "expired", RedemptionOutcome::Expired),
            (200, "replayed", RedemptionOutcome::Replayed),
            (200, "unreadable", RedemptionOutcome::Unreadable),
            (200, "something-new", RedemptionOutcome::Unreadable),
        ] {
            let body = format!(r#"{{"humanConfidence":"Medium","status":"{word}"}}"#);
            let result = HumanConfidenceRedeemResult::from_response(status, &body);
            assert_eq!(result.outcome(), outcome, "{word}");
            assert_eq!(result.status_value(), Some(word));
            assert_eq!(result.human_confidence(), HumanConfidence::Medium);
            assert_eq!(result.human_confidence_source(), None);
        }
    }

    #[test]
    fn a_success_gives_the_value_and_the_source() {
        for (word, value) in [
            ("High", HumanConfidence::High),
            ("Medium", HumanConfidence::Medium),
            ("Low", HumanConfidence::Low),
        ] {
            for source in [
                HumanConfidenceSource::Passive,
                HumanConfidenceSource::Active,
            ] {
                let body = format!(
                    r#"{{"humanConfidence":"{word}","humanConfidenceSource":"{}",
                        "status":"success","verifiedAt":"2026-11-29T10:15:30Z",
                        "secondsSinceVerified":2}}"#,
                    source.as_cloud()
                );
                let result = HumanConfidenceRedeemResult::from_response(200, &body);
                assert_eq!(result.outcome(), RedemptionOutcome::Success);
                assert_eq!(result.human_confidence(), value);
                assert_eq!(result.human_confidence_source(), Some(source));
                assert_eq!(result.seconds_since_verified(), Some(2));
                assert!(result.verified_at().is_some());
            }
        }
    }

    #[test]
    fn a_503_is_unconfirmed_whatever_its_body_holds() {
        for body in [
            "",
            "not json",
            r#"{"humanConfidence":"High","humanConfidenceSource":"Active","status":"success"}"#,
        ] {
            let result = HumanConfidenceRedeemResult::from_response(503, body);
            assert_eq!(result.outcome(), RedemptionOutcome::Unconfirmed, "{body}");
            assert_eq!(result.status_value(), Some("unconfirmed"));
            assert_eq!(result.human_confidence(), HumanConfidence::Medium);
            assert_eq!(result.human_confidence_source(), None);
        }
    }

    #[test]
    fn a_body_that_is_not_an_object_or_has_no_status_is_unreadable() {
        for body in [
            "",
            "not json",
            "[1,2]",
            r#""success""#,
            r#"{"humanConfidence":"High","humanConfidenceSource":"Active"}"#,
            r#"{"status":3}"#,
        ] {
            let result = HumanConfidenceRedeemResult::from_response(200, body);
            assert_eq!(result.outcome(), RedemptionOutcome::Unreadable, "{body}");
            assert_eq!(result.human_confidence(), HumanConfidence::Medium);
            assert_eq!(result.human_confidence_source(), None);
        }
    }

    #[test]
    fn a_success_this_client_cannot_read_is_unreadable() {
        for body in [
            r#"{"status":"success","humanConfidenceSource":"Active"}"#,
            r#"{"status":"success","humanConfidence":"high","humanConfidenceSource":"Active"}"#,
            r#"{"status":"success","humanConfidence":"Absent","humanConfidenceSource":"Active"}"#,
            r#"{"status":"success","humanConfidence":"High"}"#,
            r#"{"status":"success","humanConfidence":"High","humanConfidenceSource":"active"}"#,
        ] {
            let result = HumanConfidenceRedeemResult::from_response(200, body);
            assert_eq!(result.outcome(), RedemptionOutcome::Unreadable, "{body}");
            assert_eq!(result.human_confidence(), HumanConfidence::Medium);
            assert_eq!(result.human_confidence_source(), None);
        }
    }
}
