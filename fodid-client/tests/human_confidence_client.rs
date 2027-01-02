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

//! The Human Confidence class library against a stand-in for the cloud on a
//! local port, through the built-in transport. No real keys are used.

#![cfg(feature = "reqwest-client")]

mod stand_in;

use fodid_client::{
    Error, HumanConfidence, HumanConfidenceClient, HumanConfidenceSource, RedemptionOutcome,
};
use stand_in::StandIn;

// No run of four digits, as a port number in a message can hold one.
const LICENSE_KEY: &str = "LK-test-fake-ABCD";
const SEALED: &str = "c2VhbGVkLXRlc3QtdmFsdWU=";
const TRANSACTION: &str = "txn-test-fake";

fn client(base: &str) -> HumanConfidenceClient {
    HumanConfidenceClient::builder(LICENSE_KEY)
        .endpoint(base)
        .build()
        .expect("the client builds")
}

/// The body of a request the stand-in received.
fn body_of(request: &str) -> &str {
    request.split_once("\r\n\r\n").map_or("", |(_, body)| body)
}

/// The value of the form field `name` in a url-encoded body, decoded.
fn form_value(body: &str, name: &str) -> Option<String> {
    body.split('&').find_map(|pair| {
        let (key, value) = pair.split_once('=')?;
        (decode(key) == name).then(|| decode(value))
    })
}

/// A url-encoded value, decoded.
fn decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => out.push(b' '),
            b'%' if i + 2 < bytes.len() => {
                let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
                match u8::from_str_radix(hex, 16) {
                    Ok(byte) => {
                        out.push(byte);
                        i += 2;
                    }
                    Err(_) => out.push(b'%'),
                }
            }
            other => out.push(other),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Fail where `text` holds any run of four characters of `secret`.
fn assert_no_part(text: &str, secret: &str) {
    let characters: Vec<char> = secret.chars().collect();
    for part in characters.windows(4) {
        let part: String = part.iter().collect();
        assert!(!text.contains(&part), "'{part}' of a secret is in: {text}");
    }
}

/// A null reason in the body leaves out what the call sent, and everything
/// else in the body stays as it came.
#[tokio::test]
async fn a_null_reason_in_the_body_leaves_out_what_the_call_sent() {
    let answer = |shown: [&str; 3]| {
        format!(
            r#"{{"status":"expired","other":"{SEALED}","humanConfidenceNullReason":"Not with {}, {}, or {}."}}"#,
            shown[0], shown[1], shown[2]
        )
    };
    let sent = answer([SEALED, TRANSACTION, LICENSE_KEY]);
    for status in [200, 503] {
        let cloud = StandIn::answering(status, &sent, &[]);
        let result = client(&cloud.base)
            .redeem(SEALED, Some(TRANSACTION))
            .await
            .expect("the redemption answers");
        assert_eq!(result.body(), answer(["(hidden)"; 3]), "{status}");
    }
}

#[tokio::test]
async fn one_post_to_hc_redeem_carries_every_input_in_the_body() {
    let cloud = StandIn::answering(
        200,
        r#"{"humanConfidence":"High","humanConfidenceSource":"Active","status":"success",
            "verifiedAt":"2026-11-29T10:15:30Z","secondsSinceVerified":2}"#,
        &[],
    );
    let result = client(&cloud.base)
        .redeem(SEALED, Some(TRANSACTION))
        .await
        .expect("the redemption answers");
    assert_eq!(result.outcome(), RedemptionOutcome::Success);
    assert_eq!(result.human_confidence(), HumanConfidence::High);
    assert_eq!(
        result.human_confidence_source(),
        Some(HumanConfidenceSource::Active)
    );
    assert_eq!(result.seconds_since_verified(), Some(2));

    let received = cloud.received();
    assert_eq!(received.len(), 1, "one request");
    let request_line = received[0].lines().next().unwrap().to_owned();
    assert_eq!(request_line, "POST /api/v4/hc/redeem HTTP/1.1");
    let body = body_of(&received[0]);
    assert_eq!(form_value(body, "sealedResult").as_deref(), Some(SEALED));
    assert_eq!(
        form_value(body, "transaction").as_deref(),
        Some(TRANSACTION)
    );
    assert_eq!(form_value(body, "license").as_deref(), Some(LICENSE_KEY));
}

#[tokio::test]
async fn a_passive_success_gives_passive() {
    let cloud = StandIn::answering(
        200,
        r#"{"humanConfidence":"Low","humanConfidenceSource":"Passive","status":"success"}"#,
        &[],
    );
    let result = client(&cloud.base).redeem(SEALED, None).await.unwrap();
    assert_eq!(result.outcome(), RedemptionOutcome::Success);
    assert_eq!(result.human_confidence(), HumanConfidence::Low);
    assert_eq!(
        result.human_confidence_source(),
        Some(HumanConfidenceSource::Passive)
    );
    // With no transaction, the field is sent empty.
    let received = cloud.received();
    let body = body_of(&received[0]);
    assert_eq!(form_value(body, "transaction").as_deref(), Some(""));
}

#[tokio::test]
async fn each_other_outcome_gives_medium_and_no_source() {
    for (status, body, outcome) in [
        (
            200,
            r#"{"humanConfidence":"Medium","status":"expired"}"#,
            RedemptionOutcome::Expired,
        ),
        (
            200,
            r#"{"humanConfidence":"Medium","status":"replayed"}"#,
            RedemptionOutcome::Replayed,
        ),
        (
            200,
            r#"{"humanConfidence":"Medium","status":"unreadable"}"#,
            RedemptionOutcome::Unreadable,
        ),
        (
            503,
            r#"{"humanConfidence":"High","humanConfidenceSource":"Active","status":"success"}"#,
            RedemptionOutcome::Unconfirmed,
        ),
        (503, "", RedemptionOutcome::Unconfirmed),
        (200, "not json", RedemptionOutcome::Unreadable),
        (200, r#"["success"]"#, RedemptionOutcome::Unreadable),
        (
            200,
            r#"{"humanConfidence":"High","humanConfidenceSource":"Active"}"#,
            RedemptionOutcome::Unreadable,
        ),
    ] {
        let cloud = StandIn::answering(status, body, &[]);
        let result = client(&cloud.base)
            .redeem(SEALED, Some(TRANSACTION))
            .await
            .expect("the redemption answers");
        assert_eq!(result.outcome(), outcome, "{status} {body}");
        assert_eq!(result.human_confidence(), HumanConfidence::Medium);
        assert_eq!(result.human_confidence_source(), None);
        assert_eq!(cloud.received().len(), 1, "{status}: never repeated");
    }
}

#[tokio::test]
async fn any_other_status_is_an_error_holding_no_secret() {
    for status in [400, 401, 404, 500, 502] {
        // The service repeats everything it was sent.
        let body = format!(r#"{{"errors":["saw {SEALED} {LICENSE_KEY} {TRANSACTION}"]}}"#);
        let cloud = StandIn::answering(status, &body, &[]);
        let error = client(&cloud.base)
            .redeem(SEALED, Some(TRANSACTION))
            .await
            .expect_err("an error");
        if status == 400 {
            assert!(matches!(error, Error::InvalidArgument(_)), "{error}");
        } else {
            assert!(
                matches!(error, Error::UnexpectedStatus { endpoint: "hc/redeem", status: s, .. } if s == status),
                "{error:?}"
            );
            assert!(error.to_string().contains("hc/redeem"), "{error}");
        }
        for text in [error.to_string(), format!("{error:?}")] {
            for secret in [SEALED, LICENSE_KEY, TRANSACTION] {
                assert_no_part(&text, secret);
            }
        }
        assert_eq!(cloud.received().len(), 1, "{status}: never repeated");
    }
}

#[tokio::test]
async fn each_part_of_a_license_key_setting_is_hidden_in_an_error() {
    for status in [400, 500] {
        let cloud = StandIn::answering(status, r#"{"errors":["Refused secondkey2."]}"#, &[]);
        let error = HumanConfidenceClient::builder("FIRSTKEY1|SECONDKEY2")
            .endpoint(&cloud.base)
            .build()
            .expect("the client builds")
            .redeem(SEALED, Some(TRANSACTION))
            .await
            .expect_err("an error");
        assert!(error.to_string().contains("Refused (hidden)."), "{error}");
    }
}

#[tokio::test]
async fn a_request_that_does_not_complete_is_an_error_holding_no_secret() {
    // The client end of an open connection holds its port, so nothing else
    // can listen on it and a connection to it is refused.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let client_end = std::net::TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let base = format!("http://{}/api/v4/", client_end.local_addr().unwrap());
    let error = client(&base)
        .redeem(SEALED, Some(TRANSACTION))
        .await
        .expect_err("an error");
    assert!(matches!(error, Error::Transport(_)), "{error:?}");
    for text in [error.to_string(), format!("{error:?}")] {
        for secret in [SEALED, LICENSE_KEY, TRANSACTION] {
            assert_no_part(&text, secret);
        }
    }
}

#[test]
fn a_blank_license_key_is_refused() {
    let error = HumanConfidenceClient::builder(" ")
        .endpoint("http://127.0.0.1:1/api/v4/")
        .build()
        .expect_err("refused");
    assert!(matches!(error, Error::InvalidArgument(_)), "{error}");
}

#[test]
fn the_endpoint_ends_in_one_slash_and_the_client_shows_no_key() {
    let client = client("http://127.0.0.1:1/api/v4");
    assert_eq!(client.endpoint(), "http://127.0.0.1:1/api/v4/");
    assert_no_part(&format!("{client:?}"), LICENSE_KEY);
}
