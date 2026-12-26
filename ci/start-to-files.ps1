# Dot-sourced by the scripts that start a program and read its output from
# files while it runs or after it ends.

# Starts a program with its output and error output going to files, and gives
# its process. A name in the environment given is set for the program alone,
# and one whose value is null is left out of the program's environment.
#
# On Linux and macOS, Start-Process copies redirected output to the files
# itself. When something the program started writes after the program has
# ended, as a browser's own processes can, that copy fails on a closed file
# and ends PowerShell. There a shell points the output at the files and then
# becomes the program, so nothing is copied and the process is the program's
# own. A program that cannot be started there exits with code 126 or 127, with
# the reason in the error file, where Start-Process on Windows throws.
#
# Give full paths, as a relative one is taken from the working directory on
# Linux and macOS. On Windows an argument with a space in it is split.
function Start-ToFiles {
    param(
        [Parameter(Mandatory)][string]$FilePath,
        [string[]]$Arguments = @(),
        [Parameter(Mandatory)][string]$Output,
        [Parameter(Mandatory)][string]$Errors,
        [string]$WorkingDirectory = (Get-Location -PSProvider FileSystem).ProviderPath,
        [hashtable]$Environment = @{}
    )
    if ($IsWindows) {
        $optional = @{}
        if ($Arguments.Count -gt 0) { $optional.ArgumentList = $Arguments }
        if ($Environment.Count -gt 0) { $optional.Environment = $Environment }
        return Start-Process -FilePath $FilePath -PassThru -NoNewWindow `
            -WorkingDirectory $WorkingDirectory @optional `
            -RedirectStandardOutput $Output -RedirectStandardError $Errors
    }
    $start = [Diagnostics.ProcessStartInfo]::new("/bin/sh")
    $start.UseShellExecute = $false
    $start.WorkingDirectory = $WorkingDirectory
    foreach ($name in $Environment.Keys) {
        if ($null -eq $Environment[$name]) {
            $null = $start.Environment.Remove($name)
        } else {
            $start.Environment[$name] = $Environment[$name]
        }
    }
    $script = 'output=$1; errors=$2; shift 2; exec "$@" >"$output" 2>"$errors"'
    foreach ($argument in @("-c", $script, "sh", $Output, $Errors, $FilePath) + $Arguments) {
        $start.ArgumentList.Add($argument)
    }
    return [Diagnostics.Process]::Start($start)
}
