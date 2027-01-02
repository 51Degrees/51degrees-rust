# Tests for ci/setup-trusted-publishing.sh, run with Pester 5 or later. A
# stand-in for curl answers as crates.io does, so nothing is sent.

BeforeAll {
    $script:Bash = 'bash'
    if ($IsWindows) {
        # The bash on the path can start WSL.
        $gitBash = Join-Path $env:ProgramFiles 'Git' 'bin' 'bash.exe'
        if (Test-Path $gitBash) { $script:Bash = $gitBash }
    }

    # Runs a copy of the script for the crates named, where crates.io has the
    # crates in $Published. A crate named in $Broken gets no useful answer.
    function Invoke-Setup([string[]]$Crates, [string[]]$Published, [string]$Broken) {
        $folder = Join-Path $TestDrive ([Guid]::NewGuid())
        New-Item -ItemType Directory -Path $folder | Out-Null
        Copy-Item (Join-Path $PSScriptRoot 'setup-trusted-publishing.sh') $folder
        [IO.File]::WriteAllText((Join-Path $folder 'crates.txt'),
            "# The crates.`n`n$($Crates -join "`n")`n")
        $stand = @'
curl() {
  local url="${@: -1}" crate
  crate="${url##*[/=]}"
  case "$*" in
    *"-X POST"*)
      echo "POST" >> "$POSTS"
      echo '{"github_config":{"id":1}}' ;;
    *github_configs*) echo '{"github_configs":[]}' ;;
    *)
      if [ "$crate" = "$BROKEN" ]; then printf 500; return 22; fi
      case " $PUBLISHED " in *" $crate "*) printf 200 ;; *) printf 404 ;; esac ;;
  esac
}
export -f curl
bash setup-trusted-publishing.sh
'@
        [IO.File]::WriteAllText((Join-Path $folder 'run.sh'), ($stand -replace "`r", ''))
        $saved = @{}
        $names = @{ CARGO_REGISTRY_TOKEN = 'test-token'; PUBLISHED = $Published -join ' '
            BROKEN = "$Broken"; POSTS = 'posts.txt' }
        foreach ($name in $names.Keys) {
            $saved[$name] = [Environment]::GetEnvironmentVariable($name)
            [Environment]::SetEnvironmentVariable($name, $names[$name])
        }
        Push-Location $folder
        try {
            $output = & $script:Bash run.sh 2>&1 | Out-String
            $code = $LASTEXITCODE
            $posts = (Test-Path posts.txt) ? @(Get-Content posts.txt).Count : 0
            [pscustomobject]@{ ExitCode = $code; Output = $output; Posts = $posts }
        } finally {
            Pop-Location
            foreach ($name in $saved.Keys) {
                [Environment]::SetEnvironmentVariable($name, $saved[$name])
            }
        }
    }
}

Describe 'setup-trusted-publishing.sh' {
    It 'registers both workflows for each crate' {
        $result = Invoke-Setup 'one', 'two' 'one', 'two'
        $result.ExitCode | Should -Be 0 -Because $result.Output
        $result.Posts | Should -Be 4
        $result.Output | Should -Match 'configured for all crates\.'
    }

    It 'skips a crate that is not on crates.io yet, and succeeds' {
        $result = Invoke-Setup 'one', 'new', 'newer' 'one'
        $result.ExitCode | Should -Be 0 -Because $result.Output
        $result.Posts | Should -Be 2
        $result.Output | Should -Match '- new: not on crates\.io yet'
        $result.Output | Should -Match 'all crates but the 2 not on crates\.io yet'
    }

    It 'does not skip a crate when crates.io gives no useful answer' {
        $result = Invoke-Setup 'one' @() 'one'
        $result.Output | Should -Not -Match 'not on crates\.io yet'
        $result.Posts | Should -Be 2
    }
}
