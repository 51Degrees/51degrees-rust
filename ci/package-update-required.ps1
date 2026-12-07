param (
    [Parameter(Mandatory)][string]$RepoName,
    [string]$Version
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
. (Join-Path $PSScriptRoot 'packages.ps1')

# Called by common-ci's publish stages in place of their own check, because a
# plain tag lookup cannot tell the crates here apart. Exits 0 when the release
# plan has something in it and 1 when it is empty, as common-ci's check does.
# $Version is common-ci's label for the run and is not used here.
$plan = @(Get-CrateReleasePlan (Resolve-Path $RepoName).Path)
if ($plan.Count -eq 0) {
    Write-Output "No crate changed since its last tag, so there is nothing to publish."
    exit 1
}
Write-Output "This release publishes:"
$plan | Format-Table Name, Previous, Version, Reason -AutoSize | Out-String -Width 120 |
    ForEach-Object { $_.TrimEnd() } | Write-Output
exit 0
