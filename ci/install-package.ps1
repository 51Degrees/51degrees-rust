param (
    [Parameter(Mandatory)][string]$RepoName
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

# Called by common-ci's publish stages before the integration tests. Unpacks
# the crates build-package.ps1 put in package/ beside the repository, and
# writes examples/packages.toml, which patches each crate to its unpacked
# copy. run-integration-tests.ps1 then builds and tests the examples against
# them, as a project of your own would use them. The copies are unpacked
# outside any git checkout and away from a cxx folder, so a crate can only use
# what its package holds.
$repo = (Resolve-Path $RepoName).Path
$crates = @(Get-ChildItem -Path package -Filter '*.crate' -File)
if ($crates.Count -eq 0) {
    throw "No .crate file was found in $((Resolve-Path package).Path)."
}
$unpacked = New-Item -ItemType Directory -Path (Join-Path ([IO.Path]::GetTempPath()) "crates-$([Guid]::NewGuid())")
Push-Location $unpacked
try {
    foreach ($crate in $crates) {
        # tar is given a name with no drive, as tar on Windows reads 'D:' as a
        # remote host.
        Copy-Item -LiteralPath $crate.FullName -Destination .
        tar -xzf $crate.Name
        Remove-Item -LiteralPath $crate.Name
    }
} finally {
    Pop-Location
}
$patches = foreach ($folder in Get-ChildItem -Path $unpacked -Directory | Sort-Object Name) {
    if ($folder.Name -notmatch '^(?<name>.+)-\d+\.\d+\.\d+$') {
        throw "$($folder.Name) is not named as cargo names a packaged crate."
    }
    # TOML reads a backslash as an escape, and cargo takes a forward slash on
    # every system.
    "$($Matches.name) = { path = `"$($folder.FullName.Replace('\', '/'))`" }"
}
Set-Content -Path (Join-Path $repo 'examples' 'packages.toml') -Value (@(
    '# Written by ci/install-package.ps1. Patches each packaged crate to its unpacked copy.'
    '[patch.crates-io]') + $patches)
Write-Output "Unpacked $($crates.Count) crates into $($unpacked.FullName)."
