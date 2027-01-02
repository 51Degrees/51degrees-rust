# Human Confidence gate examples

Two small web servers that put a Human Confidence gate in front of a
retailer's product pages and price API. Each is one file, using axum, tokio
and reqwest, and no 51Degrees crate.

| Example | Description |
| --- | --- |
| `human-confidence-gate` | An unchecked session gets a holding page that loads the 51Degrees script with the Resource Key and a transaction kept in the session. The page posts the sealed value to `/human-check`, and the server redeems it with the License Key. |
| `human-confidence-ja4-gate` | No holding page. The server sends the visitor's listed headers, with the JA4 and HTTP/2 settings its TLS terminator or load balancer reports, to the cloud and reads Human Confidence from the answer. |

High serves `/products/1` and `/api/prices/1`. Low goes to
`/automated-access`, and anything else to `/challenge`. A cloud that can't
be reached in 2 seconds gives Medium. The answer is kept 30 minutes.

With `_51DEGREES_GA4_MEASUREMENT_ID` and `_51DEGREES_GA4_API_SECRET` set, the
`human-confidence-gate` holding page sends its GA4 client ID and session ID
with the sealed value, and the server sends the level to GA4 as
`derived_humanconfidence` on the page's `fod` event, through the Measurement
Protocol. `_51DEGREES_GA4_ENDPOINT` replaces GA4's collect address.

You can give the keys as options too. Each is used in place of its environment
variable, unless the option is empty. If you misspell the name of an option
that starts with a dash, the example tells you which ones it takes, and goes on
without yours.

| Option | Variable | Example |
| --- | --- | --- |
| `--resource-key <key>` | `_51DEGREES_RESOURCE_KEY` | `human-confidence-gate` |
| `--license-key <key>` | `_51DEGREES_LICENSE_KEY` | Both |

With `cargo run`, put the options after `--`, such as
`-- --license-key <key>`. Other users of the machine may be able to see a
program's options, so on a shared machine set the variables. Your shell may
keep the whole command in its history, whichever way you give the keys.

```sh
cd examples
_51DEGREES_RESOURCE_KEY=... _51DEGREES_LICENSE_KEY=... \
  cargo run -p human-confidence-gate-examples --bin human-confidence-gate
_51DEGREES_LICENSE_KEY=... _51DEGREES_JA4_HEADER=x-ja4 _51DEGREES_H2_HEADER=x-h2 \
  cargo run -p human-confidence-gate-examples --bin human-confidence-ja4-gate
```

Then open http://localhost:5151/products/1.

With no Resource Key, `human-confidence-gate` names the variable to set, links
to where a Resource Key is created, and ends.

`tests/gates.rs` starts each example as its own process against a stand-in
for the cloud on this machine.
