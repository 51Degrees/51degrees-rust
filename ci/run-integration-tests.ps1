param (
    [string]$RepoName = '.'
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true

# The tests that read the on-premise data files and the ones that parse a
# 51Did all run under cargo test in run-unit-tests.ps1, so splitting them here
# would run the same tests twice.
#
# After install-package.ps1, in common-ci's publish stages, rc is tested as
# its nightly tested it before: the workspace's own tests, clippy and the
# documentation build through run-unit-tests.ps1, then the examples against
# the packaged crates. examples/packages.toml patches each one to its unpacked
# copy. The examples' lock is resolved again with them, and the run fails if
# a packaged crate still comes from crates.io. The lock and the patches are put back
# afterwards, so a run leaves the working tree as it was.
$repo = (Resolve-Path $RepoName).Path
$examples = Join-Path $repo 'examples'
$config = Join-Path $examples 'packages.toml'
if (-not (Test-Path -LiteralPath $config)) {
    Write-Output "Covered by cargo test in run-unit-tests.ps1"
    return
}
$patched = Get-Content -LiteralPath $config |
    Where-Object { $_ -match '^([A-Za-z0-9_-]+)\s*=\s*\{\s*path\s*=' } |
    ForEach-Object { $Matches[1] }
$lock = Join-Path $examples 'Cargo.lock'
$original = $null
# Both parts run even when the first fails, so one failure does not hide the
# other, and the run fails at the end.
$failures = @()
try {
    $original = [IO.File]::ReadAllBytes($lock)
    try {
        & (Join-Path $PSScriptRoot 'run-unit-tests.ps1') -RepoName $repo
    } catch {
        Write-Output "::error::The workspace's tests, clippy or documentation build failed: $_"
        $failures += 'workspace'
    }
    Push-Location $examples
    try {
        $locked = @((Get-Content -Raw -Path 'Cargo.lock') -split '\[\[package\]\]' |
            ForEach-Object { [regex]::Match($_, '(?m)^name = "([^"]+)"').Groups[1].Value } |
            Where-Object { $patched -contains $_ } |
            Sort-Object -Unique)
        if ($locked.Count -eq 0) {
            throw "examples/Cargo.lock holds none of the packaged crates."
        }
        # Every crate is resolved again, as for a new project, because each
        # packaged crate requires the crates of its release beneath it at
        # exact versions, and the committed lock can hold a crate that
        # crates.io has since yanked, which a narrower update cannot move.
        cargo update --config packages.toml
        $fromRegistry = (Get-Content -Raw -Path 'Cargo.lock') -split '\[\[package\]\]' |
            ForEach-Object {
                $name = [regex]::Match($_, '(?m)^name = "([^"]+)"').Groups[1].Value
                if ($patched -contains $name -and $_ -match '(?m)^source = "registry') {
                    $version = [regex]::Match($_, '(?m)^version = "([^"]+)"').Groups[1].Value
                    "$name $version"
                }
            }
        if ($fromRegistry) {
            throw "These crates come from crates.io, not from the packages:`n$($fromRegistry -join "`n")"
        }
        cargo test --config packages.toml
    } catch {
        Write-Output "::error::The examples failed against the packaged crates: $_"
        $failures += 'examples'
    } finally {
        Pop-Location
    }
} finally {
    Remove-Item -LiteralPath $config
    if ($null -ne $original) {
        [IO.File]::WriteAllBytes($lock, $original)
    }
}
if ($failures) {
    throw "The release candidate failed in: $($failures -join ', ')."
}
