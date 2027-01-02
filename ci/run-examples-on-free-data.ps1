<#
.SYNOPSIS
Runs every example that needs no key as someone who has just cloned the
repository would, on the free data files with no settings, and fails when one
fails. Runs every cloud example the same way, with no key.

.DESCRIPTION
Each example runs from examples/ with every _51DEGREES_ variable removed,
so it finds the free data files in cxx/data itself. A console example is given
no arguments. Before any example starts, the data repository's script is run once,
as an example runs it, to download every free file the repository links that
is not already there, so no two examples download the same file. A try that
fails, or that does not finish in time and is stopped, is made again, and a
file still missing after the last try fails the step before the examples are
built.

The console examples must exit 0 and end with the "Find out more" section.
One that reads a 51Degrees data file must also print the contact-us link for
the Enterprise data file before that section. The pipeline examples read no
51Degrees data file, so they have no such link to give. A data file an
example could not download fails the step too. An example that runs too long
is stopped with every process it started, so a download it began cannot keep
a file open for the next one. The web examples are started, and their page is
held to the same rules.

In CI the workflow puts the free data files the examples read in cxx/data
from the assets common-ci fetches, so the script downloads nothing there. It
checks each of them is there instead, and a missing one fails the step before
the examples are built. So no example downloads a data file in CI either.

A cloud example given no resource key must say so, give the link to create
one, end with the "Find out more" section and exit 0. The cloud web examples,
the 51Did creator context demo and the Human Confidence gate do that without
starting their server, so they run here as the console examples do. No
resource key is set for any of them here, so none sends a request to the cloud
service.

The Human Confidence JA4 gate starts with no key, and answers its own pages
without the cloud service. It prints its links on the console, so they are
checked there and not in the page.

The usage-sharing example sends what it holds when it ends, so it is run with
a proxy address that nothing listens on. Nothing reaches the usage sharing
service, and the example must still end as the others do.

Each example's output is printed in a group, and the lines about the
Enterprise data file and any download are printed outside the groups so the
log shows them without opening one.

The examples are built against this tree's crates, through
ci/test-examples-against-source.ps1, which leaves the working tree as it
found it. With -Published they are built against the crates on crates.io
that examples/Cargo.lock names, as a fresh clone builds them.

.PARAMETER Root
The workspace root. Defaults to the repository this script sits in.

.PARAMETER Published
Build the examples against the published crates the committed lock names,
rather than against this tree's crates.
#>
param (
    [string]$Root = (Join-Path $PSScriptRoot ".."),
    [switch]$Published
)
$ErrorActionPreference = "Stop"
. (Join-Path $PSScriptRoot "start-to-files.ps1")

# A proxy address that nothing listens on, so what an example sends over HTTPS
# stays on this machine.
$NoNetwork = @{ HTTPS_PROXY = "http://127.0.0.1:9"; NO_PROXY = "" }

# The console examples, each run once with no arguments.
$Console = @(
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-getting-started" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-match-metrics" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-metadata" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-offline-processing" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-options-file" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-performance" },
    @{ Package = "device-detection-examples"; Bin = "dd-onprem-update-data-file" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-getting-started" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-compare" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-metadata" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-metrics" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-offline-processing" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-performance" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-suspicious" },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-onprem-update-data-file" },
    @{ Package = "pipeline-examples"; Bin = "caching"; NoDataFile = $true },
    @{ Package = "pipeline-examples"; Bin = "derived-property"; NoDataFile = $true },
    @{ Package = "pipeline-examples"; Bin = "ss-simple"; NoDataFile = $true },
    @{ Package = "pipeline-examples"; Bin = "ss-onprem"; NoDataFile = $true },
    @{ Package = "pipeline-examples"; Bin = "ss-cloud"; NoDataFile = $true },
    @{
        Package = "pipeline-examples"; Bin = "usage-sharing"; NoDataFile = $true
        Environment = $NoNetwork
    }
)

# The cloud examples, each run once with no arguments and no key. The web
# examples among them end without starting their server.
$Cloud = @(
    "dd-cloud-configurator",
    "dd-cloud-get-all-properties",
    "dd-cloud-getting-started",
    "dd-cloud-metadata",
    "dd-cloud-native-model",
    "dd-cloud-options-file",
    "dd-cloud-tac",
    "dd-web-client-only-cloud",
    "dd-web-getting-started-cloud"
) | ForEach-Object {
    @{ Package = "device-detection-examples"; Bin = $_; NoDataFile = $true; NoKey = $true }
}
$Cloud += @(
    "ipi-cloud-get-all-properties",
    "ipi-cloud-getting-started",
    "ipi-cloud-metadata",
    "ipi-cloud-mixed-getting-started",
    "ipi-web-getting-started-cloud"
) | ForEach-Object {
    @{ Package = "ip-intelligence-examples"; Bin = $_; NoDataFile = $true; NoKey = $true }
}
$Cloud += @{
    Package = "fodid-examples"; Bin = "fodid-web-creator-context"; NoDataFile = $true; NoKey = $true
}
$Cloud += @{
    Package = "human-confidence-examples"; Bin = "human-confidence-web"; NoDataFile = $true; NoKey = $true
}
$Cloud += @{
    Package = "human-confidence-gate-examples"; Bin = "human-confidence-gate"; NoDataFile = $true; NoKey = $true
}

# The web examples that need no key, each started, asked for its page and
# stopped. Each reads its port from _51DEGREES_EXAMPLE_HTTP_PORTS, except
# ss-clientside, which takes the address to listen on as its argument. Page is
# the page to ask for, when it is not the root, and ConsoleLinks marks an
# example that prints its links on the console.
$Web = @(
    @{ Package = "device-detection-examples"; Bin = "dd-web-getting-started-onprem"; Port = 5301 },
    @{ Package = "ip-intelligence-examples"; Bin = "ipi-web-getting-started-onprem"; Port = 5302 },
    @{ Package = "device-detection-examples"; Bin = "dd-web-uach"; Port = 5303 },
    @{
        Package = "pipeline-examples"; Bin = "ss-clientside"; Port = 5304
        AddressArgument = $true; NoDataFile = $true
    },
    @{
        Package = "human-confidence-gate-examples"; Bin = "human-confidence-ja4-gate"; Port = 5305
        Page = "challenge"; ConsoleLinks = $true; NoDataFile = $true
    }
)

# What the output of an example that reads a 51Degrees data file must carry,
# and what every example's output must carry.
$ContactUs = "51degrees.com/contact-us?utm_source=code"
$EnterpriseTerm = "utm_term=enterprise-data-file"
$FindOutMore = "Find out more"

# What a cloud example given no resource key must print, on either stream,
# being the campaign term of its link to create one.
$KeyLinkTerm = "utm_term=resource-key-required"

# How long one console example, or one web example's start, may take.
$TimeoutSeconds = 600

# How long one try at downloading the free data files may take, and how many
# tries are made.
$DownloadTimeoutSeconds = 600
$DownloadTries = 3

$Examples = Join-Path $Root "examples"
$Data = Join-Path $Root "cxx/data"
$Logs = Join-Path $Examples "target/free-data-logs"
$failures = [System.Collections.Generic.List[string]]::new()

# Out of the box means no settings, so every 51Degrees variable the examples
# or the engines read is removed for this process and the examples it starts.
Get-ChildItem Env: |
    Where-Object { $_.Name -like "_51DEGREES_*" } |
    ForEach-Object {
        Write-Host "Removing $($_.Name) from the environment."
        Remove-Item -Path "Env:$($_.Name)"
    }

# The path to a built example.
function Get-Exe([string]$Bin) {
    $exe = Join-Path $Examples "target/debug/$Bin"
    if ($IsWindows) { $exe += ".exe" }
    return $exe
}

# Start an example with its output going to files, and return the process.
function Start-Example([string]$Bin, [string]$Argument, [hashtable]$Environment = @{}) {
    $arguments = @{}
    if ($Argument) { $arguments.Arguments = $Argument }
    $process = Start-ToFiles -FilePath (Get-Exe $Bin) `
        -WorkingDirectory $Examples @arguments -Environment $Environment `
        -Output (Join-Path $Logs "$Bin.out.txt") `
        -Errors (Join-Path $Logs "$Bin.err.txt")
    # Reading the handle now keeps the exit code readable once it exits.
    $null = $process.Handle
    return $process
}

# Stop a process with every process it started, such as a data file download
# that would otherwise keep its partial file open after the process is gone.
function Stop-Tree($Process) {
    if (-not $Process.HasExited) {
        $Process.Kill($true)
        $Process.WaitForExit()
    }
}

# The command an example runs to download a missing data file, given no file
# names so that it downloads every file the data repository links. The script
# keeps a file that is already there.
function Get-DownloadCommand {
    if ($IsWindows) {
        $script = Join-Path $Data "get-data-files.ps1"
        return @{
            FilePath     = "pwsh"
            ArgumentList = "-NoProfile -ExecutionPolicy Bypass -File `"$script`""
        }
    }
    return @{
        FilePath     = "sh"
        ArgumentList = "`"$(Join-Path $Data "get-data-files.sh")`""
    }
}

# The free data files the examples read, in the data repository.
$ExampleDataFiles = @(
    "device-detection/51Degrees-LiteV4.1.hash",
    "device-detection/20000 Evidence Records.yml",
    "ip-intelligence/51Degrees-IPIV4AsnIpiV41.ipi",
    "ip-intelligence/51Degrees-LiteV41.ipi"
)

# In CI the free data files come from the assets common-ci fetches, which the
# workflow puts in the data repository before this runs, so nothing is
# downloaded and a file that is missing fails the step. Returns whether every
# file is there.
function Test-FetchedDataFiles {
    $missing = @($ExampleDataFiles | Where-Object {
            -not (Test-Path -LiteralPath (Join-Path $Data $_) -PathType Leaf) })
    foreach ($file in $missing) {
        $failures.Add("cxx/data/$file is missing. In CI it comes from the fetched assets, and nothing downloads it")
    }
    return $missing.Count -eq 0
}

# Outside CI, as on a fresh clone, download every free data file that is
# missing, making up to $DownloadTries tries. A try that runs out of time is
# stopped, and the size of each partial file it left is printed, so the log
# shows how far the download got. Returns whether every file is there.
function Get-FreeDataFiles {
    if ($env:GITHUB_ACTIONS -eq 'true') {
        return Test-FetchedDataFiles
    }
    $command = Get-DownloadCommand
    for ($try = 1; $try -le $DownloadTries; $try++) {
        Write-Host ("Downloading any free data file that is missing, " +
            "try $try of $DownloadTries.")
        $started = [DateTime]::UtcNow
        $process = Start-Process @command -PassThru -NoNewWindow
        $null = $process.Handle
        if ($process.WaitForExit($DownloadTimeoutSeconds * 1000)) {
            $seconds = [int]([DateTime]::UtcNow - $started).TotalSeconds
            if ($process.ExitCode -eq 0) {
                Write-Host "Every free data file is there, after $seconds seconds."
                return $true
            }
            Write-Host ("::warning::The download failed with exit code " +
                "$($process.ExitCode) after $seconds seconds.")
            continue
        }
        Stop-Tree $process
        Write-Host ("::warning::The download did not finish within " +
            "$DownloadTimeoutSeconds seconds, so it was stopped.")
        Get-ChildItem -Path $Data -Recurse -File -Include *.part, *.unpacked, *.headers |
            ForEach-Object {
                Write-Host ("  {0} held {1:N1} MB" -f $_.Name, ($_.Length / 1MB))
                Remove-Item -LiteralPath $_.FullName -Force
            }
    }
    $failures.Add("The free data files could not be downloaded in $DownloadTries tries")
    return $false
}

# An example's standard error, or an empty string.
function Get-Errors([string]$Bin) {
    $path = Join-Path $Logs "$Bin.err.txt"
    if (-not (Test-Path $path)) { return "" }
    $text = Get-Content -Raw $path
    if ($null -eq $text) { return "" }
    return $text
}

# Print an example's output in a group, then the lines about the Enterprise
# data file and the download messages with the command each ran. A page is
# split at each tag as well, so each line is a piece of text or a link rather
# than the whole page.
function Show-Output([string]$Bin, [string]$Text) {
    $errors = Get-Errors $Bin
    Write-Host "::group::$Bin output"
    Write-Host $Text
    if ($errors) {
        Write-Host "--- standard error ---"
        Write-Host $errors
    }
    Write-Host "::endgroup::"
    $Text -split '\r?\n|(?=<)' |
        Where-Object {
            $_ -match 'Enterprise data file|contact-us|Find out more|resource key'
        } |
        Select-Object -First 14 |
        ForEach-Object { Write-Host "  $Bin | $($_.Trim())" }
    $errors -split '\r?\n' |
        Where-Object { $_ -match 'downloaded|get-data-files|resource key' } |
        ForEach-Object { Write-Host "  $Bin | $($_.Trim())" }
}

# Check that `Text` carries the section, for an example that reads a
# 51Degrees data file the contact-us link before it, and for a cloud example
# run with no key the link to create one, in `Text` or in its standard error.
function Test-Output($Example, [string]$Text) {
    $bin = $Example.Bin
    $section = $Text.LastIndexOf($FindOutMore)
    if ($section -lt 0) {
        $failures.Add("$bin has no '$FindOutMore' section")
    }
    if ($Example.NoKey -and
        -not ($Text + (Get-Errors $bin)).Contains($KeyLinkTerm)) {
        $failures.Add("$bin gave no link to create a resource key")
    }
    if ($Example.NoDataFile) { return }
    $link = $Text.IndexOf($EnterpriseTerm)
    if (-not $Text.Contains($ContactUs) -or $link -lt 0) {
        $failures.Add("$bin gave no contact-us link for the Enterprise data file")
    }
    if ($section -ge 0 -and $link -gt $section) {
        $failures.Add("$bin does not end with its '$FindOutMore' section")
    }
}

function Invoke-Console($Example) {
    $bin = $Example.Bin
    Write-Host "Running $bin"
    $environment = if ($Example.Environment) { $Example.Environment } else { @{} }
    $process = Start-Example $bin "" $environment
    $finished = $process.WaitForExit($TimeoutSeconds * 1000)
    if (-not $finished) { Stop-Tree $process }
    # What the example printed is shown even when it ran out of time, so the
    # log says what it was doing.
    $text = Get-Content -Raw (Join-Path $Logs "$bin.out.txt")
    if ($null -eq $text) { $text = "" }
    Show-Output $bin $text
    if (-not $finished) {
        $failures.Add("$bin did not finish within $TimeoutSeconds seconds")
        return
    }
    if ($process.ExitCode -ne 0) {
        $failures.Add("$bin exited with code $($process.ExitCode)")
    }
    if ((Get-Errors $bin) -match 'could not be downloaded') {
        $failures.Add("$bin could not download a data file")
    }
    Test-Output $Example $text
}

function Invoke-Web($Example) {
    $bin = $Example.Bin
    $url = "http://127.0.0.1:$($Example.Port)/$($Example.Page)"
    Write-Host "Starting $bin on $url"
    ${env:_51DEGREES_EXAMPLE_HTTP_PORTS} = "$($Example.Port)"
    $argument = if ($Example.AddressArgument) { "127.0.0.1:$($Example.Port)" } else { "" }
    $process = Start-Example $bin $argument
    try {
        $deadline = [DateTime]::UtcNow.AddSeconds($TimeoutSeconds)
        $page = $null
        while ($null -eq $page -and [DateTime]::UtcNow -lt $deadline) {
            if ($process.HasExited) { break }
            try {
                $response = Invoke-WebRequest -Uri $url -TimeoutSec 10
                if ($response.StatusCode -eq 200) { $page = $response.Content }
            } catch {
                Start-Sleep -Seconds 2
            }
        }
        if ($null -eq $page) {
            $state = if ($process.HasExited) {
                "exited with code $($process.ExitCode)"
            } else {
                "did not answer within $TimeoutSeconds seconds"
            }
            $failures.Add("$bin $state")
            $page = ""
        }
        $text = $page
        if ($page -and $Example.ConsoleLinks) {
            # Stopped first, so its output file is complete and free to read.
            Stop-Tree $process
            $text = Get-Content -Raw (Join-Path $Logs "$bin.out.txt")
            if ($null -eq $text) { $text = "" }
        }
        Show-Output $bin $text
        if ($page) { Test-Output $Example $text }
    } finally {
        Stop-Tree $process
        Remove-Item Env:_51DEGREES_EXAMPLE_HTTP_PORTS -ErrorAction SilentlyContinue
    }
}

$run = {
    $all = $Console + $Cloud + $Web
    $packages = $all | ForEach-Object { $_.Package } | Select-Object -Unique
    $bins = $all | ForEach-Object { "--bin"; $_.Bin }
    $selection = $packages | ForEach-Object { "-p"; $_ }
    Write-Host "::group::Build the examples"
    if ($Published) {
        cargo build --locked @selection @bins
    } else {
        cargo build --config source.toml @selection @bins
    }
    if ($LASTEXITCODE -ne 0) {
        throw "The examples did not build."
    }
    Write-Host "::endgroup::"

    $null = New-Item -ItemType Directory -Force -Path $Logs
    foreach ($example in $Console + $Cloud) { Invoke-Console $example }
    foreach ($example in $Web) { Invoke-Web $example }
}

# Most examples read a free data file, so without them the examples are
# not built or run.
if (Get-FreeDataFiles) {
    if ($Published) {
        Push-Location $Examples
        try { & $run } finally { Pop-Location }
    } else {
        & (Join-Path $PSScriptRoot "test-examples-against-source.ps1") -Root $Root -Command $run
    }
}

if ($failures.Count -gt 0) {
    foreach ($failure in $failures) { Write-Host "::error::$failure" }
    exit 1
}
Write-Host ("Every example that needs no key ran on the free data files, and " +
    "every cloud example said how to get a key.")
