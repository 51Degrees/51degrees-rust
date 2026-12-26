param (
    # The data file change workflow passes the tools repository here, as the
    # generator runs there. This repository is found from this script instead.
    [Parameter(Mandatory)][string]$RepoName,
    # The workflow passes one data type, but this repository holds both
    # products. The accessors of both are generated in the one run, so they
    # arrive in one pull request rather than two runs pushing to the same
    # branch. Accepted so the workflow can still pass it.
    [string]$DataType
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

# Regenerates the property accessors of both products from the data file
# metadata, with the shared tools repository, when a data file changes.
$products = @(
    @{ DataType = "HashV41"; File = "device_data.rs"; Crate = "device-detection-shared" }
    @{ DataType = "IpIntelligence"; File = "ip_intelligence_data.rs"; Crate = "ip-intelligence-shared" }
)

$repoPath = "$PSScriptRoot/.."

foreach ($product in $products) {
    Write-Host "Generating the $($product.DataType) accessors"
    ./tools/ci/generate-accessors.ps1 -DataType:$($product.DataType)

    Copy-Item "tools/Rust/$($product.File)" "$repoPath/$($product.Crate)/src/"
}

# The generator writes each line as it builds it, and the crates keep their
# sources as rustfmt lays them out, which cargo fmt --check holds them to.
Push-Location $repoPath
try {
    cargo fmt -p fiftyone-device-detection-shared -p fiftyone-ip-intelligence-shared
} finally {
    Pop-Location
}
