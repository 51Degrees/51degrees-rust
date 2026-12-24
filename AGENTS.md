# AGENTS.md

A shared, tool-neutral handover for anyone (human or AI agent) working in this
repository. Keep it short and current, recording the things that are not
obvious from the code or git history, and update it as the project changes. It
is not tied to any one assistant.

If you have been asked to get an example running, follow
[Run the examples](#run-the-examples). It gives every step in order, from a
fresh clone to the output.

## Run the examples

The two on-premise getting-started examples are the ones to show first,
because they need no key and run against free data files that come with the
repository. The cloud examples need a resource key.

### Prerequisites

- Git.
- Rust 1.94 or later, the `rust-version` of both workspaces.
- A C compiler, being the Visual Studio Build Tools on Windows and GCC or
  Clang elsewhere. The `-sys` crates compile the 51Degrees C sources with the
  `cc` crate, and `aws-lc-sys`, which the HTTPS client brings in, compiles C
  too. If `aws-lc-sys` fails to build, its
  [requirements](https://aws.github.io/aws-lc-rs/requirements/index.html) list
  what it needs on each platform.
- Network access to GitHub, crates.io and the 51Degrees Distributor, from
  which the data repository's script downloads the free data files.
- PowerShell 7 (`pwsh`) on Windows, or `sh` elsewhere, for that script, and
  `pwsh` to run the examples against this checkout.

Clone the repository with its submodules.

```sh
git clone --recurse-submodules https://github.com/51Degrees/51degrees-rust.git
cd 51degrees-rust
```

In a clone made without `--recurse-submodules`, fetch them.

```sh
git submodule update --init --recursive
```

### Data files

The examples read the free data files in the
[data](https://github.com/51Degrees/data) repository, which is at `cxx/data`.
It lists each file as a `.link` file, and its script downloads the files. An
on-premise example that cannot find its file runs that script for the one file
itself, so this step is only needed to download the files ahead of time.

```sh
sh cxx/data/get-data-files.sh 51Degrees-LiteV4.1.hash 51Degrees-IPIV4AsnIpiV41.ipi
```

On Windows, run `pwsh ./cxx/data/get-data-files.ps1` with the same names. The
IP Intelligence getting-started example also reads the Lite IP Intelligence
file, `51Degrees-LiteV41.ipi`, a download of about 320 MB, which it fetches
the first time it runs.

### Run

The examples are a Cargo workspace of their own in `examples/`, which the root
`Cargo.toml` excludes, so run them from there. From the root,
`-p device-detection-examples` matches no package.

```sh
cd examples
cargo run -p device-detection-examples --bin dd-onprem-getting-started
cargo run -p ip-intelligence-examples --bin ipi-onprem-getting-started
```

The first build compiles the 51Degrees C libraries, so it is the slow one.

### What correct output looks like

- `dd-onprem-getting-started` processes a desktop and a mobile User-Agent. For
  each it prints the evidence under "Input values:" and then, under
  "Results:", the properties the Lite file carries, such as Mobile Device,
  Platform Name and Browser Name. Each property only the Enterprise data file
  carries, such as Hardware Vendor and Device Type, reads "needs the
  Enterprise data file".
- `ipi-onprem-getting-started` reads the ASN file and then the Lite IP
  Intelligence file, and for `1.1.1.1` and `2606:4700:4700::1111` prints Asn
  and AsnName from the first and RegisteredName, RegisteredOwner and
  RegisteredCountry from the second. The location properties need the
  Enterprise data file.
- Both end by naming the properties the file in use lacks, with a link to ask
  about the Enterprise data file, and a "Find out more" section.

An example that cannot find or download its data file fails with the command
to run, so an exit code of 0 means it ran against a file.

### Paths and keys from the environment

The examples read `_51DEGREES_DD_PATH` and `_51DEGREES_IPI_PATH` for a data file
elsewhere, and the cloud examples read `_51DEGREES_RESOURCE_KEY`, for which a
key comes from the
[configuration page](https://51degrees.com/configure/?utm_source=github&utm_medium=docs&utm_campaign=51degrees-rust&utm_content=agents.md&utm_term=configure).
Every name starts with an underscore, because bash and sh refuse a name that
starts with a digit, so `export` works in a shell and `$env:` in PowerShell.

```sh
export _51DEGREES_RESOURCE_KEY=<key>
cargo run -p device-detection-examples --bin dd-cloud-getting-started
```

```powershell
$env:_51DEGREES_RESOURCE_KEY = '<key>'
cargo run -p device-detection-examples --bin dd-cloud-getting-started
```

### Run them against this checkout

The examples depend on the crates published on crates.io, so by default they
show the last release and not a change made here. To run one against this
checkout, use the script CI uses, from PowerShell 7 at the repository root.
It needs the release tags, which a full clone has, and the OWID source that
the `fodid` crate compiles in, placed once as the README's "Building" section
says.

```powershell
./ci/copy-owid-source.ps1
./ci/test-examples-against-source.ps1 -Command { cargo run --config source.toml -p device-detection-examples --bin dd-onprem-getting-started }
```

The command runs in `examples/`, and with no `-Command` the script runs the
examples' tests instead. It puts the manifests and the lock back when it ends.

## Environment variable names

[`environment-variables.md`](environment-variables.md) holds every
environment variable name that the crates, tests, examples, scripts and
workflows of this repository read, with what each name holds. Every name
51Degrees defines starts with `_51DEGREES_`, each holds one thing, and none is
filled from another. Use the names the list gives, and when a change reads a
new name, add its row in the same piece of work. The name check,
[`examples/examples-shared/tests/environment_variable_names.rs`](examples/examples-shared/tests/environment_variable_names.rs),
reads the list and fails on a name that is read and has no row.

A job that calls one of common-ci's workflows passes `secrets: inherit` and
names no secret. A job of this repository's own sets each key from `secrets.`
on the step that reads it, and the cloud address from `vars.`. The name check
fails on a call that passes a secret another way, and on a Resource Key read
from `vars.`.

## What this is

The 51Degrees Rust SDK is a single Cargo workspace of libraries plus a separate
workspace of runnable examples.

- **Library workspace** (repository root): the pipeline core and engines,
  Device Detection and IP Intelligence (cloud and on-premise), the cloud
  request engine, the translation engine and the IP Intelligence country
  translation engines, the JSON and JavaScript builders, the axum web
  integration, the `fodid` 51Did reader and the 51Did data model and cloud
  engine. Each concern is its own crate so a consumer depends only on what it
  uses.
- **Example workspace** (`examples/`): excluded from the root workspace
  (`exclude = ["examples"]`). It depends on the **published** crates from
  crates.io by default, so a fresh checkout of `examples/` builds the way a
  real consumer's project would. See [examples/](examples/) below.

The three `-sys` crates (`common-sys`, `device-detection-sys`,
`ip-intelligence-sys`) link the 51Degrees C sources, which come from the `cxx`
submodule at the root of the repository
(https://github.com/51Degrees/51degrees-cxx). Its `data` submodule is the data
repository (https://github.com/51Degrees/data). It lists each free data file,
and the Device Detection evidence the examples read, as a `.link` file in
`cxx/data/device-detection` and `cxx/data/ip-intelligence`, and that
repository's script downloads them. The IP Intelligence evidence is stored in
it. Nothing here reads the older `cxx/device-detection-data` and
`cxx/ip-intelligence-data` folders. The submodule pointer
records which C commit the crates build, and the nightly pipeline moves it
with an update pull request when 51degrees-cxx changes. After a move, build
and run `pwsh ./ci/check-native-symbols.ps1`, which fails when both C
libraries define the same common C function, meaning 51degrees-cxx's
`src/common/ipiSymbols.h` lacks it.

Three crates compile in files from other 51Degrees repositories, as the other
languages do. `derived-properties/vendor` is a submodule of
[derived-properties](https://github.com/51Degrees/derived-properties), whose
scripts the derived property element embeds and whose cases its tests run. It
sits inside the crate's folder, so cargo packages the files the crate's
`include` names from it. `javascript-templates` at the root is a submodule of
[javascript-templates](https://github.com/51Degrees/javascript-templates), as
in PHP and Go, and the JavaScript builder renders the copy of its
`JavaScriptResource.mustache` committed in `javascript-builder/assets`, because
cargo packages only the files inside a crate's folder.
`ci/check-javascript-templates.ps1` fails when the copy differs from the
submodule, so after the submodule moves, copy the template across in the same
pull request. The IP Intelligence translation engines compile in the files of
`cxx/data/ip-intelligence/Translations`, the data repository inside `cxx`, and
their `build.rs` falls back to a copy inside the crate, which only a packaged
crate has.

## Building and testing

Once per clone, and again whenever the `owid-rust` submodule moves, check out
the submodules and place the OWID source that `fodid` compiles in (see
"Releasing to crates.io" below for why it is carried this way). Then download
the data files the tests read with the data repository's script, which keeps a
file that is already there (`sh cxx/data/get-data-files.sh` takes the same
names, and `-u` or `-Update` replaces a file that has a newer version):

```
git submodule update --init --recursive
pwsh ./cxx/data/get-data-files.ps1 51Degrees-LiteV4.1.hash 51Degrees-IPIV4AsnIpiV41.ipi
pwsh ./ci/copy-owid-source.ps1
```

Then, from the repository root:

```
cargo build --workspace --all-targets
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo doc --workspace --no-deps
```

CI builds with `RUSTFLAGS=-D warnings`, `RUSTDOCFLAGS=-D warnings` and
`_51DEGREES_WARNINGS_AS_ERRORS=true`, so any warning fails the build. The last
makes the -sys build scripts compile the C sources with warnings on and as
errors, `-Wall -Wextra -Werror` (`/W4 /WX` with MSVC). A user's build of the
published crates turns C warnings off (`-w`, or `/W0`). Match CI locally
before pushing.

Each `-sys` `build.rs` resolves its C sources in this order: the
`_51DEGREES_CXX_DIR` environment variable, pointing at a 51degrees-cxx checkout,
then the `cxx` submodule, then the `cxx` folder inside the crate, which only a
packaged crate has (see "Releasing to crates.io" below).

On-premise tests and examples need a data file. They find the free files in
`cxx/data`, and the tests skip cleanly when no file is present, so the offline
build and tests stay green without data. An example that cannot find its file
runs the data repository's script for that one file, with the source
`examples-51degrees-rust`, and fails with the command to run if it still
cannot find it. To run them against another file,
point the relevant variable at it: `_51DEGREES_DD_PATH` for a Device Detection
`.hash` file, `_51DEGREES_IPI_PATH` for an IP Intelligence `.ipi` file. Live
cloud tests are `#[ignore]`d and read a resource key from
`_51DEGREES_RESOURCE_KEY_BESPOKE`, the key that carries every property. The
Human Confidence tests of what the production cloud does not serve yet read
the staging cloud from `CLOUD_STAGING_ENDPOINT` and its Bespoke key from
`RESOURCE_KEY_BESPOKE_STAGING`, two names only CI sets. A cloud example reads
only `_51DEGREES_RESOURCE_KEY`, and its own live test hands it the key the
test read.

## examples/

The example crates form their own workspace so they can default to the
published crates while the library workspace builds from source.

- **Default (crates.io):** `cd examples && cargo run --bin <name>` resolves the
  released `fiftyone-*` packages from crates.io.
- **Local source:** `pwsh ci/test-examples-against-source.ps1` builds and tests
  the examples against the working tree, which is what the examples workflow
  runs. `examples/source.toml` maps every `fiftyone-*` crate to its local path
  through `[patch.crates-io]`, but Cargo only takes a patch whose version is the
  one it would pick, so a plain `cargo test --config source.toml` builds the
  published crates, which are newer than the 4.5.2 in the manifests. The script
  gives the crates a version above the published ones for the run, moves the
  examples' lock to the local copies, fails if any still comes from crates.io,
  and puts the files back afterwards. The patch paths in `examples/source.toml`
  are relative to the **repository root**, not to `examples/`.

Example binaries live in `<crate>/src/bin/*.rs` (run with `--bin`), not in an
`examples/` directory.

## Releases

Pull requests go to `rc`, not `main`, and stay drafts until they have been
reviewed, because the nightly merges any pull request into `rc` that is not a
draft and has no review requested. When a release is wanted, one pull request
merges `rc` into `main`. The Nightly Pipeline then publishes the crates that
changed, that night, or someone starts Publish on `main` sooner. The "Only rc
into main" check fails a pull request into `main` from any other branch.

## Releasing to crates.io

Releases go out from the Nightly Pipeline each night, or when a person starts
Publish on `main` by hand. Either way `publish.yml` publishes the crates that
changed on `main` through common-ci's nightly-publish, as the other languages
do, and only `main` publishes. common-ci refuses a release less than a week
after the newest release of any crate, from the date the
`_51DEGREES_WEEKLY_RELEASES_FROM` variable sets, unless a person runs
`publish.yml` with `allow-early-release`. Each crate has its own version,
tagged `<crate>/<version>` (for example `fodid/4.5.19`), and no version is
committed.
`ci/build-package.ps1` runs `ci/get-release-plan.ps1`, which applies
common-ci's `steps/release-plan.ps1` to `ci/packages.json`. A crate is
released at its last tag plus one patch when a file that counts changed since
that tag, under its folder or a path named in its `ExtraPaths`, and every
crate that depends on it is released with it. `ExtraPaths` names the
workspace `Cargo.toml` for every crate, and for a crate built from a
submodule, the submodule and the script in `ci/` that copies it in, or, for
`fiftyone-derived-properties`, the script that records its submodule's
commit. common-ci's plan leaves out its ignore list, being a change only to
Markdown, `docs`, `tests`, `test`, `examples` or LICENSE files, and calls
`ci/release-plan-filter.ps1`, which leaves out a change to a crate's
`Cargo.toml` only in the keys that describe it on crates.io or in its
`[dev-dependencies]`, a change to a Rust source file only inside items marked
exactly `#[cfg(test)]` (a file it cannot read reliably counts), and a change to
the workspace `Cargo.toml` outside `[workspace.package]` and
`[workspace.dependencies]` or only in their descriptive keys, a dotted key
counting in the table it reaches as TOML reads it. A change only
to CI files other than those scripts releases nothing.
`ci/set-crate-versions.ps1` then writes each
planned crate's version, and the version every other crate last released,
into the manifests and the requirements between them on the build machine.
The workflow refuses a crate that moves its major or minor number against its
own tags, or against its highest version on crates.io that is not yanked (for
a crate crates.io does not have, the major and minor the others share),
unless a person dispatches it with `allow-version-bump`, tests the
examples against this tree, publishes the planned crates in the order of
`ci/crates.txt` with `ci/publish-planned-crates.ps1` and
`ci/publish-crates.sh`, skipping any version already published, and tags
each crate and gives it a GitHub release with `ci/tag-crate-releases.ps1`,
whose notes list the commits since the crate's last tag that changed a file
of it that counts, merges left out.
`release-plan.yml` prints the same plan on every pull request and publishes
nothing.

Trusted publishing cannot create a crate, so a crate's first version is
published by a person. When the plan holds a crate crates.io does not have,
the publish job publishes the crates before it, then fails, naming the crate
and printing the commands that publish it by hand from the release commit
with a token of an owner of the other crates and register the workflow as
its trusted publisher. Running the failed job again then skips every
version crates.io has and finishes the release. A new run, rather than a
rerun, that finds a planned version already on crates.io stops before
publishing anything, because another run published that version from
another commit and this commit would be tagged with it.

`ci/packages.json` lists each crate `ci/crates.txt` publishes, with its
folder, its `ExtraPaths` and the crates it depends on, and a `FirstVersion`
for a crate that has never been released. `ci/check-packages.ps1` fails when
the file disagrees with the manifests and the copy scripts, so a dependency
added to a manifest is added there too. A crate with no tag of its own and no
`FirstVersion` stops the publish, and `ci/start-crate-tags.ps1` is the script
a person runs once to tag every crate at the release it was last published
from. A repository tag such as `4.5.19` above a crate's own tags also stops
the publish, because the crate was released under that tag after its tags
were made, so its tags do not mark the commit its version on crates.io came
from. `ci/start-crate-tags.ps1 -Push` then tags every crate at that release.

The crates require each other exactly, as in
`fiftyone-common-sys = { version = "=4.5.2", path = "../common-sys" }`, so a
crate of one release builds only with the crates of that release beneath it
and the C sources they carry. A plain version is a caret requirement, which
would let a fresh build of an older crate take newer `-sys` crates.
Dev-dependencies are the exception and take the plain version, because they
never reach a project's build and an exact one would force a new release of a
crate whenever a crate its tests use is released. `set-crate-versions.ps1`
writes the required crate's own version into each requirement and keeps the
requirement's operator, and `ci/check-crate-requirements.ps1`, which it runs
before and after writing,
fails on a requirement in the other form, on a published crate that requires
one `ci/crates.txt` does not publish, on a `ci/crates.txt` order that
publishes a crate before one it requires, and on finding nothing to check.

Cargo will not take two crates that share a crate beneath them from different
releases. It takes both from one release, even if that means an older version
of one, or stops with an error when the project's requirements allow none.
Crates that share nothing beneath them, such as `fodid` and
`fiftyone-device-detection`, can still come from different releases.

Authentication uses crates.io **Trusted Publishing**, where the Package job of
`publish.yml` exchanges the run's GitHub OIDC identity for a short-lived token,
so no API token is stored. crates.io matches the workflow file the run started
from, so each crate has this repository registered as a trusted publisher
twice, with `publish.yml` for a run by hand and with `nightly-pipeline.yml`
for the nightly (one-time setup in `ci/setup-trusted-publishing.sh`).
`ci/build-package.ps1` keeps the plan and the commit with the packages, and
`ci/publish-package.ps1` publishes the crates from that commit, with that
plan, once the tests of the packages have passed on every platform.

The OWID library the `fodid` crates build on is not a crates.io dependency.
Its source is compiled into `fodid` as a private module from the `owid-rust`
submodule (https://github.com/SWAN-community/owid-rust) by
`ci/copy-owid-source.ps1`, which every workflow runs before building, so no
OWID crate has to exist on any registry. The copied directory `fodid/src/owid`
is ignored by git and listed in the `fodid` manifest's `include`, so
`cargo publish` packages it.

The `-sys` crates carry their C sources the same way. Cargo will not package
files from outside a crate's folder, so before publishing
`ci/copy-cxx-sources.ps1` copies the `.c` and `.h` files each build script
compiles from the `cxx` submodule into a `cxx` folder inside the crate,
keeping the `src/` layout because the C files include each other by relative
path. Each copy is ignored by git, listed in the crate manifest's `include`,
and records the 51degrees-cxx commit in `cxx/SOURCE.txt`. A build in the
workspace reads the submodule and never needs the copy.

The IP Intelligence translation files are carried the same way.
`ci/copy-translations.ps1` copies them from the data repository inside `cxx`
into `ip-intelligence-translation/translations`, which is ignored by git and
listed in the crate's `include`, and records the data commit in
`translations/SOURCE.txt`. The derived property crate needs no copy, because
its submodule is inside its folder, but the published crate has no git to say
which commit its scripts came from, so
`ci/record-derived-properties-commit.ps1` writes that commit to
`derived-properties/SOURCE.txt`, which is ignored by git and listed in the
crate's `include`. Its `build.rs` reads the commit from git where the
submodule is checked out and from that file otherwise.

## CI gates

- `pull-request.yml` runs fmt, build, test, clippy and doc on Windows, Linux
  (two LTS) and macOS (Apple Silicon), plus a wasm32-wasip1 job, on pushes to
  `main` and on PRs into `main`, `rc` and `release/**`. Its plan job runs
  `ci/plan-pull-request-build.ps1`, which leaves macOS out of a PR into `rc`
  or a release branch and builds only the workspace members the PR changes
  and the members that depend on them, dev-dependencies included, or nothing
  when the PR changes only files no build step reads. A PR into `main`, a
  push to `main` and a run by hand build the whole workspace, on macOS too
  unless a run by hand turns it off. It builds the C
  sources and restores the data files into `cxx/data` from the one shared
  copy of the assets that common-ci's Nightly Shared Assets workflow
  downloads each day. It also runs
  `ci/check-native-symbols.ps1` and the property lookup scaling test in
  release. The wasm job builds the crates in its build list and runs the
  tests of those in its test list under wasmtime, with crates for the cloud,
  51Did, derived properties and translation among them. It then runs
  `ci/measure-wasm-size.sh` over the separate `ci/wasm-size` workspace, which
  gives the module size in `ip-intelligence-translation/README.md`.
- No test or example run downloads a data file from the data repository's
  links. `pull-request.yml`, `examples.yml`,
  `dotnet-comparison.yml`, `release-timing.yml` and both jobs of
  `publish.yml` take the free data files from the one shared copy of the
  assets that common-ci's Nightly Shared Assets workflow downloads each day,
  through `.github/actions/fetched-data-files`. That action runs common-ci's
  `fetch-assets` action, which restores them, and copies each asset into
  `cxx/data` under the name the data repository gives it. The builds that
  run through common-ci's workflows, the release candidate, the performance
  nightly and the pull request builds, take them through
  `ci/fetch-assets.ps1` instead, from the same shared copy. It also copies
  the licensed `TAC-HashV41.hash` and `51Degrees-EnterpriseIpiV41.ipi`, which
  the performance graphs measure. A file that is
  missing fails the job. `ci/run-examples-on-free-data.ps1`,
  `ci/fetch-assets.ps1` and `ci/run-performance-tests.ps1` check the
  files are there in CI rather than downloading them. `ci/setup-environment.ps1`
  doesn't, because common-ci's Pre Build runs it before anything is fetched.
  The licensed data files are not kept in the Actions cache or an artifact.
  Each job that reads one restores it from the shared copy through
  common-ci's fetch step, decrypted with `CACHE_ENCRYPTION_KEY`, and no cache
  or upload step in that job keeps a path that covers it, which
  `no_workflow_caches_a_licensed_data_file` in
  `examples/examples-shared/tests/environment_variable_names.rs` checks.
- `nightly-pipeline.yml` first runs common-ci's submodule update, which moves
  every submodule to the head of its default branch and raises a pull request
  into `rc` when one has moved, then builds the eligible pull requests into
  `rc` through common-ci's nightly checks and merges each one that passes.
  That covers `owid-rust` as well as `cxx`, so a push to the main branch of
  SWAN-community/owid-rust reaches `fodid` through the next update pull
  request once its checks pass, and is published by the first Publish run on
  `main`, nightly or by hand, after the next merge of `rc` into `main`. It sets
  `cache-assets: true`, so each build restores the
  shared copy of the assets before it runs `ci/fetch-assets.ps1`, which takes
  the Lite and ASN files through common-ci's `steps/fetch-assets.ps1` and
  copies them into `cxx/data`. Beside the
  submodule update, common-ci's package update runs `ci/update-packages.ps1`,
  which moves this repository's crates in the examples' lock to their latest
  versions on crates.io, and
  raises a pull request into `rc` when it moved, so a fresh clone builds the
  examples with the crates last released. The check of the examples against
  the published crates, run by hand in `examples.yml` and after each release
  in `publish.yml`, tests them first with the committed lock, as a fresh
  clone does, and runs every example that needs no key as a program against
  those crates with `ci/run-examples-on-free-data.ps1 -Published`, then
  tests them with the latest crates, and reads the free data files.
- `caching-wasm.yml` lints and tests `fiftyone-caching`, the loading cache
  included, on wasm32-wasip1 under wasmtime and, with default features off,
  on wasm32-unknown-unknown under Node through `ci/run-wasm-unknown.mjs`.
  Each host feature has a job too. `fastly` is tested on Viceroy, Fastly's
  local runtime. `cloudflare` runs the Worker in
  `caching/host-tests/cloudflare` on workerd through Miniflare. `spin` runs
  the component in `caching/host-tests/spin` on Spin, and that job also
  tests the crate on wasm32-wasip2 under wasmtime. Same triggers, and it
  reads no secrets.
- `cloud-request-engine-wasm.yml` runs the Worker in
  `cloud-request-engine/host-tests/cloudflare` on workerd through
  Miniflare. The Worker builds `fiftyone-cloud-request-engine` with
  `build_async` over the `cloudflare` feature's `FetchClient`, awaits
  `fetch` and processes flow data through the device detection cloud
  engine. Its requests go out through the Workers `fetch` to a stub cloud
  server that `test.mjs` serves on 127.0.0.1. wasm32-unknown-unknown has
  no clock, so the engine takes `Instant` from `web_time`, never from
  `std::time`. Same triggers, and it reads no secrets.
- `examples.yml` builds and tests `examples/` against local source
  (`source.toml`) before a release. It then runs every example that needs no
  key as a fresh clone would, with no settings, through
  `ci/run-examples-on-free-data.ps1`, which lists them. The same script
  runs every cloud example with no key, the web examples and the 51Did demo
  included, where each must give the link to create one and exit 0 without
  starting a server, and a step before it runs the cloud examples'
  ignored tests against the cloud service with the workflow's resource key,
  and the Human Confidence ones that need it against the staging cloud.
  The `usage-sharing`
  example is not in that list, because it sends to the usage sharing service
  when it ends. Its contract job builds the two device
  detection web examples the same way, through
  `ci/test-examples-against-source.ps1`, and runs the browser contract
  against them. Before the tests, `ci/start-browsers-once.ps1` starts one
  session in Chrome and one in Firefox through the drivers the suite uses,
  because the first session of a browser on a fresh runner can take longer
  than the suite allows one WebDriver command. Runs on every PR.
- `publish.yml`, called by the Nightly Pipeline or started by hand on `main`,
  publishes the crates that changed through common-ci's nightly-publish, then
  a `verify-published` job builds and tests `examples/` against the
  just-released crates.io packages. That job runs whenever a crate is tagged
  at the commit, so running the failed Package job again, after a GitHub
  release failed, still checks the release.
- `release-plan.yml` checks `ci/packages.json` against the manifests and runs
  the Pester tests of the release scripts (`ci/packages.Tests.ps1`) on Linux,
  Windows and macOS, then prints the crates a release would publish, on every
  PR into `main` or `rc`.
- `utm-link-lint.yml` checks the UTM links described below, on every PR.
- `javascript-templates-check.yml` fails when the template committed in
  `javascript-builder/assets` differs from the `javascript-templates`
  submodule, on every PR that touches either and on every push to `main` and
  `rc`.
- `fodid-demo-page.yml` opens the 51Did creator context demo's page in
  headless Chrome on its two routes with `ci/check-51did-demo-page.ps1`, and
  fails unless an identifier is created and its signature and creator context
  verify. The demo is built from this checkout's crates and calls the public
  cloud with a resource key and a license key that carry 51Did, which
  `ci/run-51did-demo-page.ps1` starts the demo with. Runs on pull requests
  that change the demo or the check.
- `dotnet-comparison.yml` runs the crates and the published .NET packages
  over the corpus in `parity/` and fails on any difference that
  `parity/allowed-differences.json` does not list with its reason. See
  [parity/README.md](parity/README.md). It runs on pushes to `main` and on
  pull requests into `main` and `release/**`.
- `nightly-release-candidate.yml` calls common-ci's nightly-release-candidate
  each night on rc. It packages the crates with the scripts common-ci's
  publish stages call (`ci/get-next-package-version.ps1`,
  `ci/package-update-required.ps1`, `ci/build-package-requirements.ps1`,
  `ci/build-package.ps1` and `ci/install-package.ps1`) and runs
  `ci/run-integration-tests.ps1` on every entry in `ci/options.json`, which
  runs the workspace's tests, clippy and the documentation build, then tests
  the examples against those packages. Nothing is published.
- `nightly-performance.yml` calls common-ci's nightly-performance each night
  on rc, on the entry in `ci/options.json` that sets `RunPerformance`, and
  feeds the documentation performance graphs. Its adapter,
  `ci/run-performance-tests.ps1`, runs the performance examples against this
  checkout's crates through `ci/test-examples-against-source.ps1` and writes
  one results file for the entry, with each metric prefixed by its product,
  as java does. In CI the examples read the Enterprise files,
  `TAC-HashV41.hash` and `51Degrees-EnterpriseIpiV41.ipi`, which
  `ci/fetch-assets.ps1` puts in `cxx/data` from the shared copy and the
  adapter names in `_51DEGREES_DD_PATH` and `_51DEGREES_IPI_PATH`, so the
  graphs measure Enterprise. A local run without them reads the free files.
  common-ci compares and draws the results. The
  graph history starts again under those names from the move onto common-ci,
  and the documentation's nightly benchmarks page names the new graphs. As in
  the other languages, common-ci's pull request builds also run the adapter
  on that entry, without comparing or drawing anything.
  A second job runs the JavaScript builder's minification performance test,
  `javascript-builder/tests/performance.rs`, in release, which fails when
  minifying adds more than its budget to a render. It is a job of its own, so
  its result and the night's graphs do not hold each other up.
- `pull-requests.yml` builds the pull requests into rc by hand through
  common-ci's nightly-pull-requests, as the Nightly Pipeline does each night.
  `release-pull-request.yml` builds the release pull request, rc into main,
  on every entry in `ci/options.json` through common-ci's
  release-pull-request. `pull-request.yml` builds both as well. See
  [ci/missing-ci-scripts.md](ci/missing-ci-scripts.md) for how this relates to
  the org-standard reusable-workflow contract.

## Conventions and gotchas

- **Generated accessors.** The strongly typed property accessors in
  `device-detection-shared/src/device_data.rs` and
  `ip-intelligence-shared/src/ip_intelligence_data.rs` are generated by the
  `PropertyGenerator` tool in the 51Degrees `tools` repository. Change the
  generator rather than editing them by hand. `ci/generate-accessors.ps1` runs
  it and formats both crates, and `data-file-change.yml` runs that through
  common-ci's nightly data file change, which opens a pull request when the
  metadata adds or changes a property, as it does for .NET and Java.
- **Feature unification with examples.** The library crates' default features
  are cloud and on-premise, and `reqwest-client` is off by default. Some tests
  are gated on `reqwest-client` and rely on it being enabled to compile. Because
  `examples/` is a separate workspace, the root `cargo build --workspace` no
  longer unifies `reqwest-client` on, so gate test-only imports and helpers on
  the exact feature whose test uses them, or `-D warnings` will fail on unused
  code.
- **UTM links.** Links to `51degrees.com` in source, docs and READMEs must
  carry the five UTM parameters in order (`utm_source`, `utm_medium`,
  `utm_campaign`, `utm_content`, `utm_term`), with `utm_campaign=51degrees-rust`. The
  lint config is `.utm-lint.json`, which allows untagged links in `Cargo.toml`
  files.
- **Code style.** Wrap code and doc comments to about 80 columns, a soft limit,
  so do not break URLs or string literals to hit it. This keeps diffs
  reviewable.
- **Caching on WebAssembly.** `fiftyone-caching` must keep building and
  running on wasm32-unknown-unknown with default features off, where the
  standard library has no clock and no randomness. Only its `pipeline`
  feature may bring in another crate from this workspace, `ahash` takes a
  build-time seed on wasm targets, and the loading cache takes every time
  from its `Clock`, never from `Instant` or `SystemTime::now`.
- **Caching host stores.** The `fastly`, `cloudflare` and `spin` modules
  compile only with their feature on their own target, and their SDKs are
  dependencies on that target alone, so a native build with every feature
  leaves them out. Logic they can share without the SDK sits outside the
  binding and is unit tested on every target. The crates in
  `caching/host-tests` are test harnesses with workspaces of their own.
  On Cloudflare the runtime stops a request that waits with nothing of its
  own pending, and refuses I/O a request makes in another request's turn.
  `cloudflare::with_context` handles both, and only the workerd job proves
  a change there.
- **MSRV.** The workspace pins `rust-version = "1.94"` (the JavaScript builder's
  minifier toolchain needs a recent compiler).

## 51Did terminology

When working on `fodid`, keep the three levels distinct. The **51Did** is the
identifier as a whole. The **envelope** (also called the wrapper) is the signed
OWID that carries it and changes on every issue. The **match key** is the
stable, comparable part of the payload, read through `FodId::match_key`.
Compare match keys, never envelopes. The payload offsets and lengths are
internal to the crate, so every field is read through its typed accessor,
and the layout is specified at
https://github.com/51Degrees/specifications/blob/main/did-specification/identifier-layout.md

## Tests that fail on timing

A test that fails on a time limit, a performance threshold or a timeout is
fixed, not run again until it passes. Either the limit is set to fit the
slowest runner the test runs on, with each runner's measurement behind it, or
the reason it takes too long is found and fixed. A failure that comes and goes
costs everyone who meets it the time to look into it.
