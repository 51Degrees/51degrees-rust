# 51Degrees Identifier Client

[![51Degrees](https://raw.githubusercontent.com/51Degrees/51degrees-rust/main/.github/images/logo-160.png "Data rewards the curious")](https://51degrees.com/?utm_source=github&utm_medium=readme&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=logo)
**Pipeline API**

[Developer Documentation](https://51degrees.com/documentation/index.html?utm_source=github&utm_medium=readme&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=documentation)

## Introduction

The server side of the **51Degrees identifier** (51Did) two-step
verification, for Rust. The
[identifiers documentation](https://51degrees.com/documentation/_identifiers__index.html?utm_source=github&utm_medium=readme&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=51did)
describes what a 51Did is and how it is used. This crate is the Rust port of
the client the .NET, Java, Node, Python and PHP packages already carry, with
the .NET `DidClient` as its model. It fetches and caches the published signing
keys, verifies a 51Did signature offline against the key in force when the
identifier was created, verifies a signature through the cloud, and redeems
the sealed creator context result a browser relays.

Reading a 51Did is the job of the [`fodid`](../fodid) crate, which this crate
builds on and re-exports. Creating one is not part of either, because a 51Did
is created from the browser through the cloud `json` endpoint, since the
identifier describes the browser's own connection.

The code blocks in this file are compiled as documentation tests of the
crate, so they stay true to the code.

## The two steps

A 51Did carries a creator context, being a record of the connection it was
created on. Checking that the identifier is being presented from that same
connection takes two steps, and the split exists so that the account's
license key never reaches the browser.

1. **The browser verifies.** The page calls the cloud's `verify-context` (or
   `verify-full`) endpoint from the browser, so the cloud sees the browser's
   own connection and compares it with the context inside the identifier.
   The cloud answers with a sealed result, which the browser cannot read or
   alter, and the page relays that result to its own server.
2. **The server redeems.** The server calls `DidClient::redeem` with the
   identifier it knows independently, the sealed result the browser relayed,
   and the license key only the server holds. The cloud opens the seal,
   confirms the result is for that identifier, is fresh and has not been
   redeemed before, and answers with a `RedeemResult`. Its `outcome()` says
   what happened, and on a success its `context()` is the verdict.

## Usage

Add the crate, turning on the built-in transport where the program runs on a
native host with a tokio runtime.

```toml
[dependencies]
fodid-client = { version = "4.6", features = ["reqwest-client"] }
```

Without the feature the crate carries no HTTP stack at all, which is what
lets it build for `wasm32-wasip1`, and the host supplies a transport by
implementing `DidHttpClient` and giving it to the builder. The examples below
take the transport as a parameter so they read the same either way. On a
native host, `Arc::new(fodid_client::ReqwestClient::default())` is the
transport to pass, or leave `http_client` out and the builder creates one.

Every method that may reach the network is `async` and is awaited. The crate
carries no async runtime of its own, so the futures run on whatever runtime
the host has, and they are not required to be `Send`, so a single-threaded
host can await them. The built-in `reqwest` transport runs on a tokio
runtime, so a program that uses it awaits the client from inside one.

### Step two, redeeming on the server

```rust,no_run
use std::sync::Arc;
use fodid::FodId;
use fodid_client::{
    ContextOutcome, DidClient, DidHttpClient, Factor, FactorOutcome, RedemptionOutcome,
};

pub async fn redeem(
    transport: Arc<dyn DidHttpClient>,
    encoded_51did: &str,
    sealed_result: &str,
    transaction: Option<&str>,
) -> Result<(), Box<dyn std::error::Error>> {
    // One client for the process. It is Send + Sync and its key cache is
    // shared, so build it once and reuse it. The license key is sent in the
    // redeem form body and in a header on the signing key fetch, never in a
    // URL, and is never exposed by the client.
    let client = DidClient::builder("your-resource-key")
        .license_key("your-license-key")
        .http_client(transport)
        .build()?;

    // The identifier the server knows independently, for example from a
    // cookie set when the identifier was created. Reading it says nothing
    // about its signature, which the redemption reports separately.
    let fod_id = FodId::from_base64(encoded_51did)?;

    let outcome = client.redeem(&fod_id, sealed_result, transaction).await?;
    match outcome.outcome() {
        RedemptionOutcome::Success => {}
        RedemptionOutcome::Expired | RedemptionOutcome::Replayed => {
            // The sealed result was too old or has been seen before.
            return Ok(());
        }
        RedemptionOutcome::Unconfirmed => {
            // The service answered 503 and could not confirm first use.
            // Nothing else is read from the answer. Not a verdict, and the
            // call may be retried.
            return Ok(());
        }
        RedemptionOutcome::Unreadable => {
            // The sealed result was not made for this 51Did, transaction
            // and license key. outcome.body() keeps the raw answer, with
            // the license key left out.
            return Ok(());
        }
    }

    // A success carries the verdict.
    match outcome.context() {
        ContextOutcome::Verified => {
            // Presented from the connection it was created on.
        }
        ContextOutcome::Mismatch => {
            // A genuine identifier presented from somewhere else. The
            // factors say which parts of the connection differ.
            if let Some(factors) = outcome.factors() {
                for (name, factor) in factors {
                    match factor {
                        FactorOutcome::Mismatch => println!("{name} differs"),
                        FactorOutcome::Verified => {}
                        // Neither is a mismatch. The checking service could
                        // not determine the factor, or the creating service
                        // recorded no value for it, so neither says anything
                        // about the connection.
                        FactorOutcome::Misconfigured => {}
                        FactorOutcome::NotRecorded => {}
                    }
                }
            }
            // The operating system and the browser each come as a name and
            // a version. A version mismatch beside a verified name is an
            // upgrade, whilst a mismatched name is a different browser.
            if outcome.factor(Factor::BrowserName) == Some(FactorOutcome::Verified)
                && outcome.factor(Factor::BrowserVersion)
                    == Some(FactorOutcome::Mismatch)
            {
                println!("the same browser, upgraded since creation");
            }
        }
        ContextOutcome::Misconfigured => {
            // The checking service, not the identifier, is at fault. Its
            // own logs name the setting to change.
        }
        ContextOutcome::InvalidDate => {
            // Created in the future or before the scheme began, so the
            // identifier is fabricated.
        }
        _ => {
            // No context to compare, or a word this client does not know.
            // outcome.body() keeps the raw answer.
        }
    }

    // The Human Confidence Value the 51Did carries, High, Medium, Low or
    // Absent, for a license key valid for Human Confidence. Any other key
    // gets the reason in its place.
    match outcome.human_confidence() {
        Some(value) => println!("Human Confidence {}", value.as_cloud()),
        None => println!("{}", outcome.human_confidence_null_reason().unwrap_or("")),
    }
    Ok(())
}

fn main() {}
```

`sealed_result` and `transaction` are sent as `sealedResult` and
`transaction`, and again under their obsolete names `result` and
`challenge`, so a service that predates the new names still answers. A
service that predates `status` sends the reason in `context` alone, and
`outcome()` is then worked out from it, so it reads the same against a
service of either age. The `ContextOutcome` members `Expired`, `Replayed`,
`Unreadable` and `Unconfirmed` are deprecated in favor of `outcome()`, and
keep working. So are `DidClientBuilder::licence_key`,
`DidClient::has_licence_key` and `LICENCE_KEY_HEADER`, the old names of
`license_key`, `has_license_key` and `LICENSE_KEY_HEADER`.

`factors()` is `Some` on a mismatch, on a misconfigured result where the
transport was compared, and whenever any factor is `NotRecorded`, whatever
the overall result. A `NotRecorded` factor is left out of the verdict, so
`Verified` can arrive beside factors that are `NotRecorded`, and the factors
then say how many the verdict rests on.

The redeem call counts as one use of the resource key, the second of the two
a browser-based context check costs. A 400 from the service comes back as
`Error::InvalidArgument` carrying the service's own message, a 404 as
`Error::NotSupported` because that host does not offer the creator context,
and any other unexpected status as `Error::UnexpectedStatus`. A value that
is not a 51Did is refused locally, before any call is made.

### Redeeming a sealed Human Confidence result

A page that runs the 51Degrees browser tests gets HumanConfidence as a sealed
result, and its own page code sends it to the server. A server that processes
the request through a Pipeline lets the Cloud Request Engine redeem it and
reads the two Properties. A server that doesn't redeems it with
`HumanConfidenceClient`, which makes one POST to `hc/redeem` with the sealed
result, the transaction the server gave the page, and the license key, all in
the form body.

```rust,no_run
use std::sync::Arc;
use fodid_client::{DidHttpClient, HumanConfidenceClient, RedemptionOutcome};

pub async fn redeem_human_confidence(
    transport: Arc<dyn DidHttpClient>,
    sealed_result: &str,
    transaction: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    // One client for the process. The license key stays on the server.
    let client = HumanConfidenceClient::builder("your-license-key")
        .http_client(transport)
        .build()?;

    let result = client.redeem(sealed_result, Some(transaction)).await?;
    match result.outcome() {
        RedemptionOutcome::Success => {
            // High, Medium or Low, and Passive or Active.
            let source = result.human_confidence_source().map(|s| s.as_cloud());
            println!("{} {:?}", result.human_confidence().as_cloud(), source);
        }
        // Expired, replayed, unreadable or unconfirmed. HumanConfidence is
        // Medium and there is no source.
        _ => println!("not redeemed: {:?}", result.outcome()),
    }
    Ok(())
}

fn main() {}
```

A 503 is `Unconfirmed`, whatever its body holds, and a 200 whose body is not
a JSON object or holds no `status` is `Unreadable`. The call is made once and
never repeated, because a sealed result redeems once. A 400 comes back as
`Error::InvalidArgument` with the service's message, and any other status as
`Error::UnexpectedStatus`. Every error leaves out the license key. The sealed
result and the transaction are left out too, apart from a match that overlaps the
license key, the value of a `license` parameter or a run of 12 or more `*`,
where only the key, the value or the run is.

The body of a result has the license key left out. The sealed result and the
transaction are left out of each null reason in it, and everything else is as
the service sent it.

### Checking a signature without the cloud

The cloud publishes the signing keys whose periods have started, plus the
next key from fifteen minutes before its start. Each entry carries its start
and its end, read through `starts_at` and `ends_at`, the end being the next
key's start, which the newest entry carries too although the next key is not
yet published, and a key is in force from its start until its end. The client
fetches the whole list on first use and holds it, adding what each later
fetch brings, so an identifier made long ago still verifies against the key
of its own period. It fetches the keys from the newest one it holds onwards
when an identifier is dated at or near the end of that key, at most once a
minute, and fetches the whole list again once a day. Concurrent callers that
each find the keys need fetching share one fetch.

A key may be replaced before its end, for example if it is compromised. The
client picks up the replacement on the first signature that fails under the
keys it holds, by fetching the keys from the one held for the identifier's
date onwards, within the same once a minute limit, and checking that
signature once more, or at the latest at the daily fetch of the whole list. A
server that holds its own copy of the key list, rather than using the
client's, follows the same rule with `covers` and `merge_keys`, and fetches
with `DidClient::fetch_keys_from`, which sends the request the client's own
fetches send and returns the answer without holding it.

The fetch is made with the license key when the builder was given one, sent
in the `X-51D-License-Key` request header, and the resource key is then left
out of the route. A call from a server carries no `Origin` or `Referer`, so
the cloud refuses one made on a resource key restricted to named web domains,
and the cloud reads the resource key first when a request carries both keys.
A server whose resource key is restricted gives the builder its license key
for that reason. Without a license key the fetch carries the resource key in
the route.

```rust,no_run
use std::sync::Arc;
use fodid::FodId;
use fodid_client::{DidClient, DidHttpClient, SignatureCheck};

pub async fn check(
    transport: Arc<dyn DidHttpClient>,
    encoded_51did: &str,
) -> Result<(), Box<dyn std::error::Error>> {
    let client = DidClient::builder("your-resource-key")
        .http_client(transport)
        .build()?;
    let fod_id = FodId::from_base64(encoded_51did)?;

    // Once the keys are cached this makes no network call.
    match client.verify_signature_detailed(&fod_id).await? {
        SignatureCheck::Verified => println!("genuine"),
        SignatureCheck::Invalid => println!("distrust this identifier"),
        SignatureCheck::NoKey => println!("no published key covers its date"),
        SignatureCheck::KeyUnusable => println!("the published key could not be read"),
    }

    // The same check through the cloud, which costs one use and needs no
    // license key.
    let genuine_by_cloud: bool = client.verify(&fod_id).await?;
    let _ = genuine_by_cloud;

    // The same again, sending the license key where the builder was given
    // one, which also answers with the Human Confidence Value the 51Did
    // carries for a license key valid for Human Confidence.
    let answer = client.verify_detailed(&fod_id).await?;
    let _ = (answer.valid(), answer.human_confidence());
    Ok(())
}

fn main() {}
```

Only `SignatureCheck::Invalid` means the identifier should be distrusted. The
other two say the check could not be made, which is an operational matter to
log rather than a fraud signal.

### Supplying a transport

Every request goes through the `DidHttpClient` trait, one awaitable `send`
that resolves to whatever the server answered, whatever the status. It
returns a `LocalBoxFuture`, a boxed future that is not required to be
`Send`, so a host whose request or response types cannot cross threads can
still implement it. A host with its own HTTP stack implements the trait and
hands the client an `Arc` of it. A transport resolves to `Err` only when the
request did not complete, because the client decides what each status means.
A transport also sends every header in `request.headers` beside the
`User-Agent`, because the signing key fetch carries the license key in one.

```rust
use fodid_client::{
    DidHttpClient, DidHttpRequest, DidHttpResponse, HttpMethod, LocalBoxFuture,
};

pub struct HostTransport;

impl DidHttpClient for HostTransport {
    fn send<'a>(
        &'a self,
        request: &'a DidHttpRequest,
    ) -> LocalBoxFuture<'a, Result<DidHttpResponse, String>> {
        Box::pin(async move {
            // Hand request.url, request.headers, request.form (url-encoded
            // for a POST) and request.user_agent to the host's own fetch,
            // await it, then return the status and body it answered with.
            let _ = (request.method == HttpMethod::Post, &request.url);
            Err("not connected in this example".to_string())
        })
    }
}

fn main() {}
```

### Endpoint

The default endpoint is the public cloud, `https://cloud.51degrees.com/api/v4/`.
A privately hosted copy of the service is reached by giving the builder its
base with `endpoint(...)`, or by setting the `_51DEGREES_CLOUD_ENDPOINT`
environment variable, which is the same variable the cloud request engine
honors.

## License

EUPL-1.2. See [LICENSE](../LICENSE).

## Find out more

The other 51Did clients this crate is a port of, and the engine repositories:

- https://github.com/51Degrees/51degrees-rust
- https://github.com/51Degrees/51degrees-dotnet/tree/main/pipeline
- https://github.com/51Degrees/51degrees-java/tree/main/pipeline
- https://github.com/51Degrees/51degrees-node/tree/main/pipeline
- https://github.com/51Degrees/51degrees-python/tree/main/pipeline
- https://github.com/51Degrees/pipeline-php-did
- https://github.com/SWAN-community/owid-rust

The OWID envelope a 51Did travels in:

- https://github.com/SWAN-community/owid/blob/main/explainer.md

On 51degrees.com:

- [51Did](https://51degrees.com/developers/51did?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=51did)
- [What a 51Did is and how it is used](https://51degrees.com/documentation/_identifiers__index.html?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=identifiers-documentation)
- [The 51Did inspector, a visual breakdown of an identifier](https://51degrees.com/developers/51did-inspector?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=51did-inspector)
- [Get a resource key](https://51degrees.com/configure/?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=configure)
- [Pricing](https://51degrees.com/pricing?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fodid-client-readme.md&utm_term=pricing)
