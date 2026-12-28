param(
    # The directory the rust workspace is checked out to. CI checks the repo out
    # into a subdirectory named after the repository, matching the other
    # languages; a local run can pass "." for the current directory.
    [string]$RepoName = ".",
    # Where the results files are written, relative to the repo directory. This is
    # the path the nightly workflow uploads and the compare-performance step reads.
    [string]$OutputDir = "test-results/performance-summary",
    # The common-ci checkout whose steps/publish-performance-results.ps1
    # validates the results file and copies it to $OutputDir. common-ci's own
    # workflows run this from their checkout, with this repository inside it,
    # and a checkout beside this repository is used otherwise.
    [string]$CommonCi = $(if (Test-Path -LiteralPath 'steps/publish-performance-results.ps1') { '.' } else { Join-Path $RepoName "../common-ci" }),
    # The ci/options.json entry the figures are for, which common-ci passes and
    # keys the graph history on. Without it, the entry that runs the
    # performance tests.
    [string]$Name = ''
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

# Checked first, so a missing checkout fails before the long build.
$publishStep = Join-Path $CommonCi "steps/publish-performance-results.ps1"
if (!(Test-Path -Path $publishStep -PathType Leaf)) {
    Write-Error "'$publishStep' was not found. Check out 51Degrees/common-ci beside this repository, or pass -CommonCi."
}

# In CI the graphs measure the Enterprise files, the TAC hash file for Device
# Detection and the Enterprise IP Intelligence file, named as such in
# _51DEGREES_DD_PATH and _51DEGREES_IPI_PATH, which the examples read before
# any free file. common-ci restores and decrypts them from the shared assets,
# and ci/fetch-assets.ps1 puts them in the data repository in the cxx
# submodule beside the evidence file the Device Detection example reads.
# Nothing downloads them, so a missing file stops the run. A local run without
# the licensed files reads the free ones: the data repository's script
# downloads the ASN file on a first run, and the example the evidence. The
# paths are resolved against $RepoName rather than the caller's current
# directory, and are absolute, because the examples run from the examples
# directory.
$data = Join-Path (Resolve-Path $RepoName).Path "cxx/data"
$evidence = Join-Path $data "device-detection/20000 Evidence Records.yml"
if ($env:GITHUB_ACTIONS -eq 'true') {
    $env:_51DEGREES_DD_PATH = Join-Path $data "device-detection/TAC-HashV41.hash"
    $env:_51DEGREES_IPI_PATH = Join-Path $data "ip-intelligence/51Degrees-EnterpriseIpiV41.ipi"
    foreach ($file in $env:_51DEGREES_DD_PATH, $env:_51DEGREES_IPI_PATH, $evidence) {
        if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
            throw "$file is missing. In CI it comes from the fetched assets, and nothing downloads it."
        }
    }
} else {
    # The script sets an exit code only when it fails, so any code an earlier
    # command left is cleared first.
    $global:LASTEXITCODE = 0
    & (Join-Path $RepoName "cxx/data/get-data-files.ps1") 51Degrees-IPIV4AsnIpiV41.ipi
    if ($LASTEXITCODE) {
        throw "The ASN data file was not downloaded."
    }
}

# Runs the 51Degrees Rust on-premise performance examples in release. Each
# example writes its own results JSON, in the shape the shared
# steps/compare-performance.ps1 reads. Their figures go into one file, which
# the shared steps/publish-performance-results.ps1 validates and copies to
# results_<Name>.json under $OutputDir. The Rust on-premise engines call the
# C libraries in the cxx submodule through FFI, so the figures track the
# native C performance.
#
# Name is the configuration the graph history is keyed on, and the prefixed
# metric names in the file are its series, so neither may change.
$performanceExamples = @(
    @{ Name = "DeviceDetection-OnPremise"; Product = "DeviceDetection"; Package = "device-detection-examples"; Bin = "dd-onprem-performance" }
    @{ Name = "IpIntelligence-OnPremise"; Product = "IpIntelligence"; Package = "ip-intelligence-examples"; Bin = "ipi-onprem-performance" }
)
if (-not $Name) {
    $Name = (Get-Content -Raw (Join-Path $PSScriptRoot 'options.json') | ConvertFrom-Json |
        Where-Object RunPerformance | Select-Object -First 1).Name
    if (-not $Name) {
        throw "No entry in ci/options.json sets RunPerformance, so pass -Name."
    }
}

# Absolute, because the examples run from the examples directory. Not under
# test-results/performance, where common-ci's Publish Test Results step reads
# every JSON file as a test report and fails on these.
$resultsDir = Join-Path (Resolve-Path $RepoName).Path "target/performance"
New-Item -ItemType Directory -Force $resultsDir | Out-Null
foreach ($example in $performanceExamples) {
    $example.Results = Join-Path $resultsDir "results_$($example.Name).json"
    # A file left by an earlier run would otherwise pass for this run's figures.
    Remove-Item -Path $example.Results -Force -ErrorAction SilentlyContinue
}

# The examples depend on the published crates. ci/test-examples-against-source.ps1
# points them at this checkout for the run and puts the manifests and the lock
# back afterwards, so the figures are for the code being tested and not for the
# last release. The closure carries the list above into that script.
$runExamples = {
    foreach ($example in $performanceExamples) {
        Write-Host "Running performance example '$($example.Bin)'..."
        cargo run --release --config source.toml -p $example.Package --bin $example.Bin -- --json-output $example.Results
    }
}.GetNewClosure()
& (Join-Path $PSScriptRoot "test-examples-against-source.ps1") -Command $runExamples

# common-ci reads one results file per ci/options.json entry, named after the
# entry. Both examples measure the same things under the same names, so each
# metric is prefixed with its product, as in java.
$summary = @{ HigherIsBetter = [ordered]@{}; LowerIsBetter = [ordered]@{} }
foreach ($example in $performanceExamples) {
    $figures = Get-Content -Raw -LiteralPath $example.Results | ConvertFrom-Json -AsHashtable
    $count = 0
    foreach ($section in 'HigherIsBetter', 'LowerIsBetter') {
        if ($figures[$section]) {
            foreach ($metric in $figures[$section].Keys) {
                $summary[$section]["$($example.Product)_$metric"] = $figures[$section][$metric]
                $count++
            }
        }
    }
    # Otherwise one product's series would stop with the night still green.
    if ($count -eq 0) {
        throw "$($example.Bin) wrote no figures to $($example.Results)."
    }
}
$summaryFile = Join-Path $resultsDir "performance-summary-$Name.json"
$summary | ConvertTo-Json -Depth 5 | Set-Content -LiteralPath $summaryFile
& $publishStep -SourceFile $summaryFile -Name $Name -RepoName $RepoName -SummaryDir $OutputDir
