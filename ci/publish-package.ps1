param (
    [Parameter(Mandatory)][string]$RepoName,
    [Parameter(Mandatory)][string]$OrgName,
    [string]$Version,
    [bool]$DryRun = $false
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
. (Join-Path $PSScriptRoot 'packages.ps1')

# Called by common-ci's nightly-publish.package.ps1, from the Package job of
# publish.yml, which has the short-lived crates.io token as
# CARGO_REGISTRY_TOKEN. common-ci clones the branch as it is now, which can be
# ahead of the commit build-package.ps1 packaged and the tests passed on, so
# the clone is moved back to that commit, and the crates are published from
# it with the plan build-package.ps1 kept, as publish.yml did before. cargo
# publishes from a source tree, not from a .crate file, so the sources are
# written again here as they were for the packages. $Version is common-ci's
# label for the run and is not used.

# Each crate is tagged and released on its own, so the shared tag step, which
# would tag the run's single version, is skipped.
$global:SkipUpdateTag = $true

$package = (Resolve-Path package).Path
$planFile = Join-Path $package 'release-plan.json'
$commitFile = Join-Path $package 'commit.txt'
foreach ($file in $planFile, $commitFile) {
    if (-not (Test-Path -LiteralPath $file -PathType Leaf)) {
        throw "$file is missing, so it is not known what build-package.ps1 packaged."
    }
}
$commit = "$(Get-Content -LiteralPath $commitFile)".Trim()
if ($commit -cnotmatch '^[0-9a-f]{40}$') {
    throw "$commitFile does not hold a commit."
}

$repo = (Resolve-Path $RepoName).Path
# Only a commit of the branch is published, so a package artifact from
# another branch cannot be released from this one.
$PSNativeCommandUseErrorActionPreference = $false
git -C $repo merge-base --is-ancestor $commit HEAD
$onBranch = $LASTEXITCODE -eq 0
$PSNativeCommandUseErrorActionPreference = $true
if (-not $onBranch) {
    throw "$commit, which the packages were built from, is not on the branch being published."
}
git -C $repo checkout --quiet --detach $commit
git -C $repo submodule update --init --recursive
Write-Output "Publishing from $commit, the commit the packages were built and tested from."

Initialize-CrateSources $repo $planFile
& (Join-Path $PSScriptRoot 'publish-planned-crates.ps1') -PlanFile $planFile -RepoPath $repo -DryRun:$DryRun
& (Join-Path $PSScriptRoot 'tag-crate-releases.ps1') -RepoName $repo -PlanFile $planFile `
    -Repository "$OrgName/$(Split-Path -Leaf $repo)" -DryRun:$DryRun
