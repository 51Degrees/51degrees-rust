# Tests for ci/start-to-files.ps1, run with Pester 5 or later.

BeforeAll {
    . (Join-Path $PSScriptRoot 'start-to-files.ps1')
    $script:Helper = Join-Path $PSScriptRoot 'start-to-files.ps1'
    $script:Root = Join-Path ([IO.Path]::GetTempPath()) "start to files $([Guid]::NewGuid())"
    New-Item -ItemType Directory -Path $Root | Out-Null
    $script:Out = Join-Path $Root 'out.txt'
    $script:Err = Join-Path $Root 'err.txt'

    # A program that does what its body says.
    function New-Program {
        param($Name, $WindowsBody, $ShellBody)
        if ($IsWindows) {
            $path = Join-Path $Root "$Name.cmd"
            Set-Content -LiteralPath $path -Value "@echo off`r`n$WindowsBody"
        } else {
            $path = Join-Path $Root $Name
            Set-Content -LiteralPath $path -Value "#!/bin/sh`n$ShellBody"
            chmod +x $path
        }
        return $path
    }
}

AfterAll {
    Remove-Item -Recurse -Force -LiteralPath $Root -ErrorAction SilentlyContinue
}

Describe 'Start-ToFiles' {
    It 'sends each kind of output to its file and gives the exit code' {
        $program = New-Program 'both' "echo to output`r`necho to errors 1>&2`r`nexit /b 3" `
            "echo to output`necho to errors >&2`nexit 3"

        $process = Start-ToFiles -FilePath $program -Output $Out -Errors $Err
        $null = $process.Handle
        $process.WaitForExit(30000) | Should -BeTrue

        $process.ExitCode | Should -Be 3
        (Get-Content -Raw $Out).Trim() | Should -Be 'to output'
        (Get-Content -Raw $Err).Trim() | Should -Be 'to errors'
    }

    It 'passes the arguments' {
        $program = New-Program 'arguments' 'echo %1,%2' 'echo "$1,$2"'

        $process = Start-ToFiles -FilePath $program -Arguments '--port', '5100' -Output $Out -Errors $Err
        $process.WaitForExit(30000) | Should -BeTrue

        (Get-Content -Raw $Out).Trim() | Should -Be '--port,5100'
    }

    It 'sets and removes variables for the program alone, in the folder given' {
        $program = New-Program 'environment' `
            "echo %_51DEGREES_EXAMPLE_HTTP_PORTS%`r`nif defined _51DEGREES_EXAMPLE_URL echo still there`r`ncd" `
            "echo `"`$_51DEGREES_EXAMPLE_HTTP_PORTS`"`nif [ -n `"`${_51DEGREES_EXAMPLE_URL+x}`" ]; then echo still there; fi`npwd -P"
        $folder = Join-Path $Root 'folder'
        New-Item -ItemType Directory -Path $folder | Out-Null
        $saved = ${env:_51DEGREES_EXAMPLE_URL}
        ${env:_51DEGREES_EXAMPLE_URL} = 'here'
        try {
            $process = Start-ToFiles -FilePath $program -Output $Out -Errors $Err -WorkingDirectory $folder `
                -Environment @{ _51DEGREES_EXAMPLE_HTTP_PORTS = 'given'; _51DEGREES_EXAMPLE_URL = $null }
            $process.WaitForExit(30000) | Should -BeTrue
            ${env:_51DEGREES_EXAMPLE_URL} | Should -Be 'here'
        } finally {
            ${env:_51DEGREES_EXAMPLE_URL} = $saved
        }

        ${env:_51DEGREES_EXAMPLE_HTTP_PORTS} | Should -BeNullOrEmpty
        $lines = @(Get-Content $Out)
        $lines.Count | Should -Be 2
        $lines[0] | Should -Be 'given'
        $lines[1] | Should -BeLike '*folder'
    }

    It 'gives the process of the program, so that stopping it stops the program' {
        $program = New-Program 'waits' 'ping -n 60 127.0.0.1 >nul' 'echo $$; exec sleep 60'
        Remove-Item $Out -ErrorAction SilentlyContinue

        $process = Start-ToFiles -FilePath $program -Output $Out -Errors $Err
        if (-not $IsWindows) {
            # The program prints its own process ID when it has started.
            $deadline = [DateTime]::UtcNow.AddSeconds(30)
            while (-not (Get-Content $Out -ErrorAction SilentlyContinue) -and [DateTime]::UtcNow -lt $deadline) {
                Start-Sleep -Milliseconds 100
            }
            [int](Get-Content $Out) | Should -Be $process.Id
        }
        $process.HasExited | Should -BeFalse
        $process.Kill($true)
        $process.WaitForExit(30000) | Should -BeTrue
    }

    It 'gives an exit code and the reason when the program is not there' -Skip:$IsWindows {
        $process = Start-ToFiles -FilePath (Join-Path $Root 'missing') -Output $Out -Errors $Err
        $process.WaitForExit(30000) | Should -BeTrue

        $process.ExitCode | Should -BeIn 126, 127
        Get-Content -Raw $Err | Should -Match 'missing'
    }

    # The caller runs in its own PowerShell here, because a late write used to
    # end the whole process rather than fail inside it.
    It 'carries on when something the program started writes after it ends' {
        $program = New-Program 'writes-late' `
            "start /b cmd /c `"ping -n 2 127.0.0.1 >nul & echo late & echo late 1>&2`"`r`nexit /b 0" `
            "( i=0; while [ `$i -lt 30 ]; do sleep 0.1; echo late; echo late >&2; i=`$((i+1)); done ) &`nexit 0"
        $caller = Join-Path $Root 'caller.ps1'
        Set-Content -LiteralPath $caller -Value @'
param($Helper, $Program, $Out, $Err)
$ErrorActionPreference = "Stop"
. $Helper
$process = Start-ToFiles -FilePath $Program -Output $Out -Errors $Err
while (-not $process.HasExited) { Start-Sleep -Milliseconds 50 }
Start-Sleep -Seconds 4
"reached the end"
'@

        $printed = & (Get-Process -Id $PID).Path -NoProfile -File $caller $Helper $program $Out $Err 2>&1 | Out-String

        $LASTEXITCODE | Should -Be 0 -Because $printed
        $printed.Trim() | Should -Be 'reached the end'
        Get-Content -Raw $Out | Should -Match 'late'
    }
}

Describe 'the scripts in ci' {
    # Start-Process with redirected output is the call that crashes.
    It 'start no program with Start-Process and redirected output' {
        $found = Get-ChildItem $PSScriptRoot -Filter *.ps1 |
            Where-Object { $_.Name -notlike 'start-to-files*' } |
            Select-String -Pattern '-RedirectStandard(Output|Error)' |
            ForEach-Object { "$($_.Filename):$($_.LineNumber)" }

        $found | Should -BeNullOrEmpty
    }
}
