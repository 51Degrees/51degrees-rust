[![51Degrees](https://raw.githubusercontent.com/51Degrees/51degrees-rust/main/.github/images/logo-160.png "Data rewards the curious")](https://51degrees.com/?utm_source=github&utm_medium=readme&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=logo)

# 51Degrees Agent Signature

`AgentSignatureElement` for the 51Degrees pipeline: checks the HTTP Message
Signature an automated agent sends under the IETF Web Bot Auth protocol, and
reports what the signature proves.

This crate is part of the [51Degrees](https://51degrees.com/?utm_source=github&utm_medium=readme&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=introduction) Rust solution for high-performance
device detection and IP intelligence, available both on-premise from a local
data file and from the 51Degrees cloud.

## What it does

An agent is a program that fetches pages on someone's behalf, such as a search
crawler or a tool that reads pages for a person. An agent that signs its
requests sends three headers, `Signature`, `Signature-Input` and
`Signature-Agent`, as
[RFC 9421](https://www.rfc-editor.org/rfc/rfc9421.html) and the Web Bot Auth
drafts describe. The element rebuilds the text the agent signed from the
request, fetches the public key the agent publishes, and checks the signature
with Ed25519, RSA-PSS with SHA-512 or ECDSA over P-256.

It reports twelve properties under the element data key `agent-signature`.

| Property | What it holds |
| --- | --- |
| `AgentSignature` | Absent, Invalid, Unverified, Timeout or Verified. Always has a value. |
| `AgentSignatureReason` | Why, as one of 19 reason codes. Always has a value. |
| `AgentSignatureAgent` | The `Signature-Agent` member value as the agent sent it. |
| `AgentSignatureKeyId` | The `keyid` parameter, the thumbprint of the key. |
| `AgentSignatureAlgorithm` | The algorithm the signature was checked with. |
| `AgentSignatureCreated` | When the signature was made. |
| `AgentSignatureExpires` | When the signature stops being valid. |
| `AgentSignatureNonce` | The `nonce` parameter, for the caller to check is never reused. |
| `AgentSignaturePurpose` | What the agent says it uses fetched pages for. |
| `AgentSignatureName` | The name from the agent card. |
| `AgentSignatureProductToken` | The name the agent answers to in a robots.txt file. |
| `AgentSignatureCardUrl` | The address of the agent card. |

Each property with no value says why. Almost no traffic is signed today, so a
request with no signature reports Absent, which is never evidence against the
request, and the element never fails a request whatever the headers hold.

### A signed request is a crawler's

A request that carries a Web Bot Auth signature is a crawler's, whether or not
the signature verifies. So where device detection ran before the element, the
element sets device detection's `IsCrawler` True for such a request, whatever
device detection found from the user agent, and Human Confidence after it
gives Low. A request carries a Web Bot Auth signature when it has both the
`Signature` and `Signature-Input` headers, and at least one of its signatures
is tagged `web-bot-auth`, as section 5.2 of the
[protocol draft](https://datatracker.ietf.org/doc/draft-ietf-webbotauth-httpsig-protocol/)
says. A `Signature-Agent` header alone, one of the two headers alone, or a
signature with another tag doesn't count, and leaves `IsCrawler` as device
detection found it. Where no device detection ran before it, the element sets
nothing.

Add the element after device detection, and outside any parallel group. A
member of a group writes only its own element data, so in a group the element
sets no `IsCrawler`, though it still gives its own properties. The pipeline
is still built either way, and the build writes a warning where device
detection runs after the element, or where the element is a member of a
parallel group.

## Using it

The crate isn't published on crates.io, so take it from this repository. Take
`fiftyone-pipeline-core`, and every other 51Degrees crate your application
uses, from the same place, so that they all share one copy of each crate. A
51Degrees crate from crates.io beside them would bring a second copy of
`fiftyone-pipeline-core`, and the element wouldn't fit your pipeline. Pin a
commit with `rev`, so that a build doesn't move with the branch.

Turn on the `reqwest-client` feature for the built-in HTTP client, which
follows no redirects, or supply a client of your own with `set_http_client`.

```toml
[dependencies]
fiftyone-agent-signature = { git = "https://github.com/51Degrees/51degrees-rust", rev = "<commit>", features = ["reqwest-client"] }
fiftyone-pipeline-core = { git = "https://github.com/51Degrees/51degrees-rust", rev = "<commit>" }
```

```rust
use std::sync::Arc;

use fiftyone_agent_signature::AgentSignatureElement;
use fiftyone_pipeline_core::Pipeline;

let element = AgentSignatureElement::builder().build()?;
let pipeline = Pipeline::builder()
    .add_element(Arc::new(element))
    .build()?;

let mut data = pipeline.create_flow_data_with(evidence);
data.process()?;

let result = data.get(AgentSignatureElement::KEY).unwrap();
println!("{:?}", result.agent_signature());
```

The element accepts eight evidence keys, being the three signature headers,
`header.host`, `header.protocol`, `server.request-method`,
`server.request-path` and `server.request-query`. A signature that covers the
method, the path or the query needs the last three, exactly as the request
line carried them. The web integration in `fiftyone-pipeline-web` fills them
where its adapter supplies the request line.

With `set_trust_forwarded_evidence` on, the element also accepts the same
eight names under `query.`, such as `query.signature` and
`query.request-path`, for a service that receives evidence forwarded by a
caller's own pipeline. With the option off, which is the default, it accepts
`query.signature` and `query.signature-input` alone. With it on, the element reads
the `query.` keys where `query.signature` or `query.signature-input` holds
something, and the request's own headers where both are blank or missing. It
never reads a mix of the `query.` keys and the `header.` and `server.` keys.

A signature may cover any request header, but the element reads a covered
header only from the first eight keys above, under the prefix the signature
arrived under.
A signature covering any other header, such as `content-type`, reports
Unverified with the reason ComponentUnavailable, with forwarded evidence
trusted or not. The element does not read such a header from other evidence or
from the web request the web integration gives as `server.http-request`,
because a header outside the accepted evidence is outside the cache keys, the
ETag and the `Vary` header, so a cached Verified answer could otherwise be
given to a request that differs only in that header. A signature covering
`@authority` and `signature-agent`, as the protocol draft's own example does,
needs only the accepted headers.

A signature can cover the scheme of the request, on its own or as part of the
address. For a signature under the `query.` keys, the scheme is
`query.protocol` and nothing else, whatever `set_fixed_scheme` says. For any
other, the element takes the scheme from the first of these that applies.

1. The scheme set with `set_fixed_scheme`.
2. The `Forwarded`, `X-Origin-Proto`, and `X-Forwarded-Proto` headers, if
   `set_trust_forwarded_evidence` is on. If two of them disagree, or one can't
   be read, the scheme isn't known.
3. `server.request-scheme`, the scheme of the connection.
4. `header.protocol`, if there's no `server.request-scheme` and none of those
   three headers.

If the scheme isn't known, a signature that needs it is Unverified with the
reason ComponentUnavailable.

axum doesn't say if a connection is secured, so `fiftyone-pipeline-web-axum`
gives an empty `server.request-scheme`. Call `set_fixed_scheme("https")` if
people reach your site over HTTPS. That's also the right setting if your
gateway takes HTTPS and calls your site over HTTP.

Sometimes a request has no signature headers, but its query string or form has
a `signature` and a `signature-input` that says `web-bot-auth`. That's a
signature another server passed on. The element doesn't check it and reports
Unverified with the reason ForwardedNotTrusted. The server that received the
headers is the place to check it.

The element also holds what it reads to these rules.

- The host of an address in `Signature-Agent` is an IPv6 address in square
  brackets, or labels with a single dot between them and an optional dot at the
  end. A label holds ASCII letters, digits, hyphens, and underscores, starts
  with a letter or a digit, and has at most 63 characters. Any other host is
  Malformed.
- A key is used only where its `kty` and `crv` are written exactly as RFC 7518
  and RFC 8037 register them, so `p-256` is not `P-256`.
- A `Signature`, `Signature-Input`, or `Signature-Agent` header that holds only
  spaces and tabs counts as not sent.
- `@authority` and `@target-uri` leave out an empty port, as in `example.com:`,
  the same way as the default port of the scheme.
- A covered component whose value is not ASCII reports ComponentUnavailable.
- A key directory or an agent card is read to 64 levels of nesting. A deeper
  one cannot be read.

## Fetching keys

The first request from an agent starts one fetch of the agent's key directory
on a thread of its own and waits for at most the wait budget, 350 milliseconds
by default. Where the fetch has not finished by then, the request reports
Timeout and the fetch carries on, so a later request from that agent finds the
keys. This is deliberate, and not a fault. A request with more than one
signature waits for one wait budget in all, across every key directory and
registry card it needs, and a registry card is waited for last. The
directories are held in a bounded cache for a day, a failed fetch is
remembered for five minutes, and no more than 64 fetches run at once for one
element. `ReqwestClient` looks each host name up on a thread of its own, which
can outlast its fetch, and no more than 256 lookups run at once for one
client. A key directory fetch refused at either limit reports
DirectoryUnavailable and isn't remembered, so the next request from that agent
tries again. A client of your own that calls `ReqwestClient` cannot pass on that
a lookup was refused at the limit, so that failure is remembered as any other
is. A fetch connects only to an address that the IANA IPv4 and IPv6
Special-Purpose Address Registries don't mark as not globally reachable (RFC
6890 sections 2.2.2 and 2.2.3, with globally reachable as RFC 8190 section 2.1
defines it), and never to a multicast or IPv6 site-local (RFC 3879) address. An
IPv6 address that carries an IPv4 address is held to the same rule for the IPv4
address it carries. The rule covers an address written in the URI and every
address a host name resolves to. `ReqwestClient` resolves the name itself, once, checks each
address and connects only to one that passed, and it reads no proxy from the
environment. Where several passed, it tries a TCP connection to each in order,
except the last, and tries at most eight. Each attempt has an equal share of the
time left among the addresses still to try. The request then goes, over a
connection of its own, to the first address that took one, or to the last where
none did. Where the request's own connection can't be made, the addresses after
that one are tried in the same way. That connection has all the time that is
left and not a share, so where the address gives it no answer, the fetch ends at
its timeout and no other address is tried. All of it is within the one fetch
timeout. The request is sent by a reqwest client that sends one at a time and
has a thread of its own. It is taken once the address is chosen, is built when
none is idle, and is kept for later fetches, so there are at most as many as
requests that were being sent at once. A client supplied with `set_http_client`
resolves names itself, so it must apply the same rule when it connects, or send
the fetches through a proxy that does. A document that arrives from any address
other than the one asked for is refused.

A warning is logged once an hour for each address and kind of document whose
fetch was tried and failed, for up to 1,000 of them an hour. A key directory's
or card's address that the element does not fetch is logged at debug level,
except that a name a client of your own refuses is logged as a warning, because
the element cannot tell why that client failed. A client that never returns is not stopped, and each hour's
first Timeout for that directory is logged as a warning. The cards that
registries list are held to the same rule and limit, counted apart from the
cards that requests name. A warning at the end of each registry read says how
many of its cards could not be read, where any could not, and a line whose
address is not one to fetch is not counted as a card. The warning of a shared
secret, once an hour for each key id, and the one of a first Timeout, once an
hour for each directory, have the same limit.

Each address, key id, and failure reason in a log entry about a request is
written as `FlowData::error_log_text` gives it, before it is cut to 200
characters. A cloud request engine in the same pipeline leaves out the License
Key, the sealed result, and the transaction there. A fetch runs on a thread of
its own, so its entries use a copy of the request's evidence, and have
`(hidden)` alone for an address or a reason where the pipeline is gone or an
element has replaced a value in it.

Where registries of agent cards are configured, each must be HTTPS with no user
information. A registry at an address that a fetch doesn't connect to isn't
read, and a warning in the log says so. A registry, and each card it lists, is
kept for one hour from the end of its own fetch. The next signature that names a
key directory or a `jwks_uri` then starts a new read in the background, and
nothing is fetched while none arrives. Each fetch has a fetch timeout of its
own, and the read goes on to the end of the list, unless a client hasn't
returned a second after that time. Until the new read has a card, the one from
the read before is used in its own hour. Where neither is there, the request
waits within its wait budget and the first fetch timeout of the read. A registry
or card that cannot be fetched, for any reason, is tried again at the next read.
Each registry is read on its own, and where two have a card for the same keys,
the first one set counts, once it has its card. Only the card properties are
affected.

## Settings

| Builder method | Default |
| --- | --- |
| `set_http_client` | The built-in client, with the `reqwest-client` feature |
| `set_cache_size` | 1000 directories |
| `set_cache_lifetime` | 24 hours |
| `set_negative_cache_lifetime` | 5 minutes |
| `set_wait_budget` | 350 milliseconds |
| `set_fetch_timeout` | 5 seconds |
| `set_clock_skew` | 60 seconds |
| `set_max_lifetime` | No limit |
| `set_registry` | None |
| `set_trust_forwarded_evidence` | Off. Turn it on only in a service of your own that only your own servers can call |
| `set_fixed_scheme` | None. Otherwise `http` or `https` |
| `set_allow_legacy_signature_agent` | On |
| `set_allow_inline_directory` | Off |
| `set_max_response_bytes` | 262,144 bytes |
| `set_reachability_check_url` | None |

## License

Licensed under the European Union Public Licence v1.2 (EUPL-1.2). See the
[repository](https://github.com/51Degrees/51degrees-rust) for the full text.

## Find out more

- Source and issues: [github.com/51Degrees/51degrees-rust](https://github.com/51Degrees/51degrees-rust)
- API documentation: [docs.rs/fiftyone-agent-signature](https://docs.rs/fiftyone-agent-signature)
- The element specification: [51Degrees/specifications](https://github.com/51Degrees/specifications/blob/main/pipeline-specification/pipeline-elements/agent-signature-element.md)
- Device detection, which gives `IsCrawler`, `CrawlerName` and `IsArtificialIntelligence`: [51degrees.com/device-detection](https://51degrees.com/device-detection?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=device-detection)
- Build custom data services with the Pipeline API: [51degrees.com/build-your-own](https://51degrees.com/build-your-own?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=build-your-own)
- Pipeline API documentation: [51degrees.com/documentation](https://51degrees.com/documentation/_pipeline_api__index.html?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=documentation)
- About 51Degrees: [51degrees.com](https://51degrees.com/?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=about)
- Data files and pricing: [51degrees.com/pricing](https://51degrees.com/pricing?utm_source=docs.rs&utm_medium=package&utm_campaign=51degrees-rust&utm_content=fiftyone-agent-signature-readme.md&utm_term=pricing)
