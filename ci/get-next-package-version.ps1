param (
    [Parameter(Mandatory)][string]$RepoName,
    [Parameter(Mandatory)][string]$VariableName
)
$ErrorActionPreference = "Stop"
$PSNativeCommandUseErrorActionPreference = $true
. (Join-Path $PSScriptRoot 'packages.ps1')

# common-ci's publish stages carry one version through their jobs. Each crate
# here has its own version, so that one is only a label for the run: the
# highest version the release plan gives, or, when it releases nothing, the
# highest version a crate last released. package-update-required.ps1 decides
# whether anything is released, and build-package.ps1 gives each crate its own
# version, from the same plan.
$repo = (Resolve-Path $RepoName).Path
$packages = Get-Packages $repo
$plan = @(Get-CrateReleasePlan $repo $packages)
$versions = if ($plan.Count -gt 0) {
    @($plan | ForEach-Object { "$($_.Version)" })
} else {
    @((Get-CrateVersions $repo $plan $packages).Values)
}
$label = $versions | Sort-Object { [version]$_ } | Select-Object -Last 1
Set-Variable -Scope Global -Name $VariableName -Value $label
