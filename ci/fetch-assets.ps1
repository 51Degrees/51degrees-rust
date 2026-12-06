$ErrorActionPreference = "Stop"

# The free data files the tests read, each with the folder of the data
# repository in the cxx submodule where the tests look for it. common-ci's
# steps/fetch-assets.ps1 finds them in ./assets, where each build restores the
# one shared copy of the assets that common-ci's Nightly Shared Assets
# workflow downloads each day, and downloads nothing in GitHub Actions. The
# builds run this script from the common-ci checkout, where that step and
# ./assets are found.
$data = "$PSScriptRoot/../cxx/data"
$assets = [ordered]@{
    '51Degrees-LiteV4.1.hash'      = 'device-detection'
    '20000 Evidence Records.yml'   = 'device-detection'
    '51Degrees-IPIV4AsnIpiV41.ipi' = 'ip-intelligence'
}

./steps/fetch-assets.ps1 -Assets @($assets.Keys)
foreach ($asset in $assets.Keys) {
    Copy-Item -LiteralPath "assets/$asset" -Destination "$data/$($assets[$asset])"
}

# Nothing downloads the data files and the tests skip without them, so a
# missing one stops the build here. common-ci runs this script before
# setup-environment.ps1 in every stage that tests, and its Pre Build, which
# fetches nothing, runs only setup-environment.ps1.
foreach ($asset in $assets.Keys) {
    $path = "$data/$($assets[$asset])/$asset"
    if (-not (Test-Path -LiteralPath $path -PathType Leaf)) {
        throw "$path is missing after copying it from the fetched assets."
    }
}
