# Tests for ci/publish-package.ps1, run with Pester 5 or later.
#
# Each test copies the script into a folder of its own beside stand-ins for
# packages.ps1, publish-planned-crates.ps1 and tag-crate-releases.ps1, which
# record how they were called, and runs it as common-ci's
# nightly-publish.package.ps1 does, from the folder above a clone of a
# repository with a package/ folder beside it. Nothing is published.

BeforeAll {
    $script:Source = Join-Path $PSScriptRoot 'publish-package.ps1'

    function New-Run {
        $root = Join-Path $TestDrive "run-$([Guid]::NewGuid())"
        $ci = New-Item -ItemType Directory (Join-Path $root 'scripts')
        Copy-Item $script:Source $ci
        $log = Join-Path $root 'calls.txt'
        Set-Content (Join-Path $ci 'packages.ps1') @"
function Initialize-CrateSources([string]`$RepoPath, [string]`$PlanFile) {
    "Initialize `$(git -C `$RepoPath rev-parse HEAD) `$PlanFile" | Add-Content '$log'
}
"@
        Set-Content (Join-Path $ci 'publish-planned-crates.ps1') @"
param([string]`$PlanFile, [string]`$RepoPath, [switch]`$DryRun)
"Publish `$(git -C `$RepoPath rev-parse HEAD) `$PlanFile `$DryRun" | Add-Content '$log'
"@
        Set-Content (Join-Path $ci 'tag-crate-releases.ps1') @"
param([string]`$RepoName, [string]`$Repository, [string]`$PlanFile, [switch]`$DryRun)
"Tag `$(git -C `$RepoName rev-parse HEAD) `$Repository `$PlanFile `$DryRun" | Add-Content '$log'
"@

        $repo = Join-Path $root '51degrees-rust'
        git init --quiet $repo
        foreach ($name in 'first', 'second') {
            git -C $repo -c user.name=test -c user.email=test@example.com `
                commit --quiet --allow-empty -m $name
        }
        $package = New-Item -ItemType Directory (Join-Path $root 'package')
        Set-Content (Join-Path $package 'release-plan.json') '{"Releases": [], "Versions": {}}'
        Set-Content (Join-Path $package 'commit.txt') (git -C $repo rev-parse HEAD~1)
        return [pscustomobject]@{
            Root = $root
            Script = Join-Path $ci 'publish-package.ps1'
            Repo = $repo
            Package = $package.FullName
            Log = $log
            First = git -C $repo rev-parse HEAD~1
        }
    }

    function Invoke-Run($Run, [bool]$DryRun = $false) {
        Push-Location $Run.Root
        try {
            & $Run.Script -RepoName '51degrees-rust' -OrgName '51Degrees' -Version '4.6.4' -DryRun $DryRun
        } finally {
            Pop-Location
        }
    }
}

Describe 'publish-package.ps1' {

    AfterEach {
        $global:SkipUpdateTag = $null
    }

    It 'publishes and tags from the commit the packages were built from, with their plan' {
        $run = New-Run
        Invoke-Run $run | Out-Null
        $plan = Join-Path $run.Package 'release-plan.json'
        Get-Content $run.Log | Should -Be @(
            "Initialize $($run.First) $plan"
            "Publish $($run.First) $plan False"
            "Tag $($run.First) 51Degrees/51degrees-rust $plan False"
        )
        $global:SkipUpdateTag | Should -BeTrue
    }

    It 'passes a dry run on to the publish and the tags' {
        $run = New-Run
        Invoke-Run $run -DryRun $true | Out-Null
        Get-Content $run.Log | Select-Object -Skip 1 | ForEach-Object { $_ | Should -Match ' True$' }
    }

    It 'refuses a commit that is not on the branch being published' {
        $run = New-Run
        git -C $run.Repo switch --quiet --orphan other
        git -C $run.Repo -c user.name=test -c user.email=test@example.com `
            commit --quiet --allow-empty -m other
        { Invoke-Run $run } | Should -Throw '*is not on the branch being published*'
        Test-Path $run.Log | Should -BeFalse
    }

    It 'refuses a package folder without <_>' -ForEach @('release-plan.json', 'commit.txt') {
        $run = New-Run
        Remove-Item (Join-Path $run.Package $_)
        { Invoke-Run $run } | Should -Throw "*$_ is missing*"
        Test-Path $run.Log | Should -BeFalse
    }

    It 'refuses a commit file that holds no commit' {
        $run = New-Run
        Set-Content (Join-Path $run.Package 'commit.txt') 'main; rm -rf /'
        { Invoke-Run $run } | Should -Throw '*does not hold a commit*'
        Test-Path $run.Log | Should -BeFalse
    }
}
