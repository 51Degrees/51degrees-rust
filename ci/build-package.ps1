param (
    [Parameter(Mandatory)][string]$RepoName,
    [string]$Version
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
. (Join-Path $PSScriptRoot 'packages.ps1')

# Called by common-ci's publish stages. Packages the crates the release plan
# publishes, each at its own version, into package/ beside the repository,
# which common-ci keeps for the test stage. When the plan publishes nothing,
# every published crate is packaged at the version it last released, so the
# tests still have packages to install, as in the other languages. The
# versions and the copied sources are written as publish.yml writes them
# before cargo publish. $Version is common-ci's label for the run and is not
# used. Nothing is published here.
$repo = (Resolve-Path $RepoName).Path
# A file of its own, so two runs on one machine cannot share it.
$planFile = Join-Path ([IO.Path]::GetTempPath()) "release-plan-$([Guid]::NewGuid()).json"
try {
    & (Join-Path $PSScriptRoot 'get-release-plan.ps1') -RepoPath $repo -OutFile $planFile
    $plan = Read-ReleasePlan $planFile
    & (Join-Path $PSScriptRoot 'set-crate-versions.ps1') -PlanFile $planFile -Root $repo
} finally {
    Remove-Item -LiteralPath $planFile -ErrorAction SilentlyContinue
}
$crates = if ($plan.Releases.Count -gt 0) { @($plan.Releases.Name) } else { @($plan.Versions.Keys) }
foreach ($copy in 'copy-owid-source.ps1', 'copy-cxx-sources.ps1', 'copy-translations.ps1',
        'record-derived-properties-commit.ps1') {
    & (Join-Path $PSScriptRoot $copy) -RepoRoot $repo
}

# The crates are packaged together, so a crate that requires another at a
# version crates.io does not have yet resolves it from this checkout. Where
# cargo puts them is asked from the same folder, as CARGO_TARGET_DIR or a
# cargo setting there can move them from target/.
Push-Location $repo
try {
    cargo package --no-verify --allow-dirty @($crates | ForEach-Object { '-p', $_ })
    $target = (cargo metadata --format-version 1 --no-deps | ConvertFrom-Json).target_directory
} finally {
    Pop-Location
}
$folder = New-Item -ItemType Directory -Force -Path package
# Only this run's crates, so a folder used before installs nothing else.
Remove-Item -Path (Join-Path $folder '*.crate') -ErrorAction SilentlyContinue
foreach ($crate in $crates) {
    $file = Join-Path $target "package/$crate-$($plan.Versions[$crate]).crate"
    Copy-Item -LiteralPath $file -Destination $folder
}
Write-Output "Packaged $($crates.Count) crates into $($folder.FullName)."
