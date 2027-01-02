# Human Confidence example

Human Confidence says how likely it is that a person is looking at a web
page. This crate is a small web server and one page that show it working,
the way a publisher's website would use it. It's a web demo rather than a
console program, because the browser tests only run in a browser.

| Example | Description |
| --- | --- |
| `human-confidence-web` | A demo web server that serves `assets/page.html`, asks the cloud for the passive result, and reads the two Properties the cloud request engine gives for the sealed active level. It uses axum and reqwest, as the other Rust web examples do. |

## The flow

The page shows three rows, one for each step.

1. **Passive.** The server asks the cloud itself, sending the visitor's
   request headers and IP address. It passes on only the headers the cloud
   lists in its `evidencekeys`, so headers such as `Authorization` stay on
   the server. It never passes on `ja4`, `h2`, or `client-ip` headers, or
   any header the cloud also lists as a value the server measures, because
   Human Confidence judges those only as a server measures them. This
   example sends no JA4 or HTTP/2 settings at all, and the IP address it
   sends is the one the visitor connected from. The call presents the
   Resource Key, so the cloud answers it as it answers a browser.
   `HumanConfidence` is a sealed result, not a level, and any source the
   cloud gives comes beside it. The server tells the page the result is
   sealed and never shows it as a level. The server asks rather than
   reading a level from the page, because a level sent by a browser can be
   forged.
2. **Active.** The page loads the 51Degrees client script, which runs the
   browser tests. They take a few seconds. When the script completes,
   `HumanConfidenceSource` is `Active` where the browser ran the tests and
   `Passive` where it couldn't, and `HumanConfidence` holds a sealed value
   either way. The browser can't read it or change it.
3. **Read.** When the server serves the page, it gives the page an id and
   keeps a transaction for it. The page loads the client script from an
   address that carries the transaction, so the sealed value is bound to
   this page. The page hands the sealed value and its id to the server as
   `humanconfidence` and `humanconfidencepage`. The server processes them
   as evidence through a Pipeline with the cloud request engine, which
   redeems the sealed value with the License Key and the kept transaction
   in its call to the cloud, and reads the two Properties with
   `human_confidence`: `HumanConfidenceSource`, `Passive` or `Active` as
   the cloud gives it, and `HumanConfidence`, the level. Where the sealed
   value wasn't redeemed, `HumanConfidence` is `Medium` and
   `HumanConfidenceSource` has no value, with a message that says why. A
   page id the server didn't give, or one already used, is not
   redeemed. The example never redeems a sealed value itself. The server
   writes the two Properties to its log and answers the page with no body,
   so the page never holds the level. Anything done with the level, such
   as a decision or an analytics value, is done on the server.

At startup the server checks the cloud's `accessibleproperties` for the
Resource Key. If the key doesn't include `HumanConfidence`, the server reads
the property once through a Pipeline, and the console and the page show the
package's message that says why it has no value. They also say the key doesn't
include it and link to
[contact us](https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-examples-readme.md&utm_term=human-confidence).

## On your own page

The page code always sends the sealed value to the server, whatever
`HumanConfidenceSource` is, as the parameter `humanconfidence`, with the page
id the server gave it as `humanconfidencepage`. It never reads
`HumanConfidenceSource` to decide whether to send. These are the lines the
page writes, with `PAGE` being the page id and `/active` the server's own
address:

```js
fod.complete(function (data) {
  var body = new URLSearchParams();
  body.set("humanconfidence", data.derived.humanconfidence);
  body.set("humanconfidencepage", PAGE);
  fetch("/active", { method: "POST", body: body });
});
```

Naming `HumanConfidence` makes the client script run the browser tests and
send their answers with one more request, so its complete handlers run later
than they otherwise would, by the time the tests take and that request. A
page that wants the first response's Properties sooner reads them through
the client script's change handlers.

Where a page sets a Content Security Policy, the browser tests run only if
it allows these:

| Directive | Must allow |
| --- | --- |
| `script-src` | The cloud's host, and `'unsafe-eval'` |
| `connect-src` | The cloud's host |
| `worker-src` | `blob:` |

A page whose policy blocks any of them runs no browser tests, and its
`HumanConfidenceSource` stays `Passive`.
## What you need

- **A Resource Key** for an account on the Pro or Bespoke plan, with the
  properties `HumanConfidence` and `HumanConfidenceSource`.
- **Leave the Resource Key's domain list empty,** or include `localhost`
  and the server's own address. The server calls the cloud with the same
  key, and a call from a server has no `Origin` header, so a key limited to
  domains is refused.
- **A License Key** of the same account. The cloud request engine redeems
  with it. It never goes in the page. Without it every sealed value reads as
  `Medium`.

## Environment variables

| Variable | Meaning |
| --- | --- |
| `_51DEGREES_RESOURCE_KEY` | The Resource Key. Required. |
| `_51DEGREES_LICENSE_KEY` | A License Key of the same account. Server side only. The cloud request engine redeems with it. |
| `_51DEGREES_CLOUD_ENDPOINT` | Optional. The API base including the `/api/v4/` segment. It defaults to `https://cloud.51degrees.com/api/v4/`. |
| `_51DEGREES_EXAMPLE_HTTP_PORTS` | Optional. The port to listen on. It defaults to `5151`. |

## How to run

From the `examples` directory, in a bash shell:

```sh
export _51DEGREES_RESOURCE_KEY="your Resource Key"
export _51DEGREES_LICENSE_KEY="your License Key"
cargo run -p human-confidence-examples --bin human-confidence-web
```

Or in PowerShell:

```
$env:_51DEGREES_RESOURCE_KEY = "your Resource Key"
$env:_51DEGREES_LICENSE_KEY = "your License Key"
cargo run -p human-confidence-examples --bin human-confidence-web
```

Then open `http://localhost:5151/` in a browser. The server listens on
every interface, so the page can also be opened from a second device on
the same network. To build against the local
source tree rather than the published crates, add `--config source.toml` as
for the other example crates.

The tests run against a fake cloud on a local port, with
`cargo test -p human-confidence-examples`. Four more run against the cloud
service, and are ignored otherwise:
`cargo test -p human-confidence-examples -- --ignored`. With a Resource Key
in `_51DEGREES_RESOURCE_KEY_BESPOKE`, one checks that the key includes
`HumanConfidence`. The production cloud does not serve
`HumanConfidenceSource` yet, so the other three ask the staging cloud that
`CLOUD_STAGING_ENDPOINT` names, with the Bespoke key in
`RESOURCE_KEY_BESPOKE_STAGING`, and skip when either is not set. Only CI sets
those two names. They check that a passive call naming both properties
gets a sealed result, with any source given being `Passive` or `Active`,
and that the demo's passive call shows that result as sealed, with no
level. With a key outside the Bespoke product
in `_51DEGREES_RESOURCE_KEY_BASIC`, the same call answers the source as
null, with the reason. The
active source comes back only to a browser that has run the tests, so these
tests don't check it.

## What you should see

1. The first row shows the source the cloud gave, if any, and `sealed value`
   in place of a level. Where the cloud gives no value, the row shows the
   cloud's reason, and where it leaves the property out, the package's
   message.
2. After a few seconds, the second row shows `Active`, or `Passive` where
   the tests couldn't run, and a sealed value.
3. The third row says the sealed value was read on the server. The
   server's console shows the source the cloud gave, `Passive` or
   `Active`, and the level it read, or, where the sealed value wasn't
   redeemed, `Medium` and the message that says why.

If the second row shows `Passive`, the browser tests didn't run. The cloud
you're using may not have the tests yet, or the page's policy may block
them. The sealed value is sent to the server and read all the same.

## What a run costs

Every call to the cloud is one use against the subscription behind the
keys. A page load makes several, the server's passive call, the client
script's calls, and the call that redeems the sealed value. With a Resource
Key that doesn't include `HumanConfidence`, the server also asks for the
property when it starts, after the Cloud Request Engine's two requests for
what the key allows.

## Find out more

- [Documentation](https://51degrees.com/documentation/index.html?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-examples-readme.md&utm_term=find-out-more)
- [Pricing](https://51degrees.com/pricing?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-examples-readme.md&utm_term=find-out-more)
- [Contact us](https://51degrees.com/contact-us?utm_source=code&utm_medium=example&utm_campaign=51degrees-rust&utm_content=examples-human-confidence-examples-readme.md&utm_term=find-out-more)
