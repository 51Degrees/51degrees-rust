param (
    [Parameter(Mandatory)][string]$RepoName
)
$ErrorActionPreference = "Stop"

# Called by common-ci's publish stages on each entry of ci/options.json before
# the crates are packaged. The other languages build their native libraries
# here, one per platform. Each -sys crate here carries the C sources and
# compiles them in its build script on the machine that builds it, so there is
# nothing to build ahead of packaging.
Write-Output "The -sys crates compile their C sources where they are built, so $RepoName has nothing to build before packaging."
