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

//! No call to the cloud follows a redirect, through the built-in transport,
//! against stand-ins on local ports. A redirect answer is an
//! [`Error::UnexpectedStatus`] naming the endpoint and the status, holding
//! no credential, and the server it points to receives nothing.

#![cfg(feature = "reqwest-client")]

mod stand_in;

use fodid::{Creator, Crypto, FodId};
use fodid_client::{DidClient, Error, HumanConfidenceClient};
use stand_in::StandIn;

// No run of four digits, as a port number in a message can hold one.
const RESOURCE_KEY: &str = "RK-test-fake-QRST";
const LICENCE_KEY: &str = "LK-test-fake-ABCD";
const SEALED: &str = "c2VhbGVkLXRlc3QtdmFsdWU=";
const TRANSACTION: &str = "txn-test-fake";

/// The redirect statuses a call must not follow.
const REDIRECTS: [u16; 5] = [301, 302, 303, 307, 308];

/// A stand-in answering with `status` and a `Location` on a second
/// stand-in, which is returned beside it.
fn redirecting(status: u16) -> (StandIn, StandIn) {
    let target = StandIn::answering(200, "{}", &[]);
    let location = format!("{}elsewhere", target.base);
    let cloud = StandIn::answering(status, "", &[("Location", location.as_str())]);
    (cloud, target)
}

/// A 51Did signed now, as the cloud would make one.
fn fod_id() -> FodId {
    let creator = Creator::new("51degrees.com", Crypto::new()).expect("create creator");
    let mut payload = vec![0u8; 5 + 32];
    payload[0] = 0b0000_0001;
    FodId::from_owid(creator.create(payload).expect("sign")).expect("a 51Did")
}

/// Fail where `text` holds any run of four characters of `secret`.
fn assert_no_part(text: &str, secret: &str) {
    let characters: Vec<char> = secret.chars().collect();
    for part in characters.windows(4) {
        let part: String = part.iter().collect();
        assert!(!text.contains(&part), "'{part}' of a secret is in: {text}");
    }
}

/// Assert `error` is the redirect from `endpoint`, holding no secret, and
/// that `target` received nothing.
fn assert_not_followed(error: Error, endpoint: &str, status: u16, target: &StandIn) {
    match &error {
        Error::UnexpectedStatus {
            endpoint: named,
            status: answered,
            ..
        } => {
            assert_eq!(*named, endpoint);
            assert_eq!(*answered, status);
        }
        other => panic!("not a redirect failure: {other:?}"),
    }
    let shown = error.to_string();
    assert!(shown.contains(endpoint), "{shown}");
    assert!(shown.contains(&status.to_string()), "{shown}");
    for text in [shown, format!("{error:?}")] {
        for secret in [RESOURCE_KEY, LICENCE_KEY, SEALED, TRANSACTION] {
            assert_no_part(&text, secret);
        }
    }
    assert!(target.received().is_empty(), "the redirect was followed");
}

fn did_client(base: &str, licence: bool) -> DidClient {
    let builder = DidClient::builder(RESOURCE_KEY).endpoint(base);
    let builder = if licence {
        builder.license_key(LICENCE_KEY)
    } else {
        builder
    };
    builder.build().expect("the client builds")
}

#[tokio::test]
async fn the_key_fetch_does_not_follow_a_redirect() {
    for licence in [false, true] {
        for status in REDIRECTS {
            let (cloud, target) = redirecting(status);
            let error = did_client(&cloud.base, licence)
                .fetch_keys_from(None)
                .await
                .expect_err("a redirect is a failure");
            assert_not_followed(error, "key", status, &target);
        }
    }
}

#[tokio::test]
async fn verify_does_not_follow_a_redirect() {
    let fod_id = fod_id();
    for status in REDIRECTS {
        let (cloud, target) = redirecting(status);
        let error = did_client(&cloud.base, true)
            .verify_detailed(&fod_id)
            .await
            .expect_err("a redirect is a failure");
        assert_not_followed(error, "verify", status, &target);
    }
}

#[tokio::test]
async fn redeem_does_not_follow_a_redirect() {
    let fod_id = fod_id();
    for status in REDIRECTS {
        let (cloud, target) = redirecting(status);
        let error = did_client(&cloud.base, true)
            .redeem(&fod_id, SEALED, Some(TRANSACTION))
            .await
            .expect_err("a redirect is a failure");
        assert_not_followed(error, "redeem", status, &target);
    }
}

#[tokio::test]
async fn the_human_confidence_redeem_does_not_follow_a_redirect() {
    for status in REDIRECTS {
        let (cloud, target) = redirecting(status);
        let error = HumanConfidenceClient::builder(LICENCE_KEY)
            .endpoint(&cloud.base)
            .build()
            .expect("the client builds")
            .redeem(SEALED, Some(TRANSACTION))
            .await
            .expect_err("a redirect is a failure");
        assert_not_followed(error, "hc/redeem", status, &target);
        assert_eq!(cloud.received().len(), 1, "one request, never repeated");
    }
}
