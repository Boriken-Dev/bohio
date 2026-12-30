param(
    [string]$Program,
    [string]$Arguments,
    [string]$Directory,
    [bool]$Clear,
    [string[]]$Names,
    [object[]]$Values,
    [int]$Size,
    [bool]$Feed
)
begin {
    $process = $null
    # Members, not variables: a function that sets one must not make its own.
    $state = @{ over = $false; moved = $false }
    $mode = [string]$ExecutionContext.SessionState.LanguageMode
    if ($mode -ne 'FullLanguage') {
        @{ language = $mode }
        $state.over = $true
        return
    }

    # taskkill follows parents, so the tree is ended while its root still runs.
    function Stop-Tree {
        if ($process -and -not $process.HasExited) {
            try {
                $kill = New-Object System.Diagnostics.ProcessStartInfo
                $kill.FileName = "$env:SystemRoot\System32\taskkill.exe"
                $kill.Arguments = "/T /F /PID $($process.Id)"
                $kill.UseShellExecute = $false
                $kill.CreateNoWindow = $true
                [void][System.Diagnostics.Process]::Start($kill).WaitForExit(5000)
            } catch {}
            try { $process.Kill() } catch {}
        }
    }

    # Writes what the program has written, waiting up to $wait milliseconds for some. Sets $state.moved.
    function Read-Output([int]$wait) {
        $state.moved = $false
        $waiting = New-Object System.Collections.Generic.List[System.Threading.Tasks.Task]
        for ($i = 0; $i -lt 2; $i++) { if ($reads[$i]) { $waiting.Add($reads[$i]) } }
        if ($waiting.Count -eq 0) {
            if ($wait -gt 0 -and -not $process.HasExited) { [void]$process.WaitForExit($wait) }
            return
        }
        [void][System.Threading.Tasks.Task]::WaitAny($waiting.ToArray(), $wait)
        for ($i = 0; $i -lt 2; $i++) {
            if ($reads[$i] -and $reads[$i].IsCompleted) {
                $count = 0
                try { $count = $reads[$i].Result } catch {}
                if ($count -le 0) { $reads[$i] = $null; continue }
                $piece = New-Object byte[] $count
                [System.Array]::Copy($buffers[$i], $piece, $count)
                $reads[$i] = $streams[$i].ReadAsync($buffers[$i], 0, $Size)
                $state.moved = $true
                @{ stream = $i + 1; data = $piece }
            }
        }
    }

    # Writes the exit code once the program has ended and its output is read. A process it left behind may hold the
    # output open, so a program that ended and has been silent for a second is taken to be done.
    function Write-End {
        if ($state.over -or -not $process.HasExited) { return }
        if ($reads[0] -or $reads[1]) {
            if ($quiet.ElapsedMilliseconds -lt 1000) { return }
        }
        $process.WaitForExit()
        $state.over = $true
        @{ exit = $process.ExitCode }
    }

    function Invoke-Drain([int]$wait, [int]$most) {
        for ($turn = 0; $turn -lt $most; $turn++) {
            Read-Output $wait
            if (-not $state.moved) { break }
            $quiet.Restart()
        }
        Write-End
    }

    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $Program
    $info.Arguments = $Arguments
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.RedirectStandardInput = $true
    $info.RedirectStandardOutput = $true
    $info.RedirectStandardError = $true
    if ($Directory) { $info.WorkingDirectory = $Directory }
    else { $info.WorkingDirectory = (Get-Location).ProviderPath }
    if ($Clear) { $info.Environment.Clear() }
    for ($i = 0; $i -lt $Names.Count; $i++) {
        if ($null -eq $Values[$i]) { [void]$info.Environment.Remove($Names[$i]) }
        else { $info.Environment[$Names[$i]] = [string]$Values[$i] }
    }
    try {
        $process = [System.Diagnostics.Process]::Start($info)
    } catch {
        $cause = $_.Exception
        if ($cause.InnerException) { $cause = $cause.InnerException }
        @{ error = [int]$cause.NativeErrorCode; message = [string]$cause.Message }
        $state.over = $true
        return
    }
    @{ pid = $process.Id }
    $streams = @($process.StandardOutput.BaseStream, $process.StandardError.BaseStream)
    $buffers = @((New-Object byte[] $Size), (New-Object byte[] $Size))
    $reads = @($streams[0].ReadAsync($buffers[0], 0, $Size), $streams[1].ReadAsync($buffers[1], 0, $Size))
    $quiet = [System.Diagnostics.Stopwatch]::StartNew()
    # The stream itself: closing the writer over it may first write a byte order mark.
    if (-not $Feed) { $process.StandardInput.BaseStream.Close() }
}
process {
    if (-not $Feed -or $state.over) { return }
    $finished = $false
    try {
        if ($_ -is [string]) {
            Stop-Tree
        } elseif ($_.Length -gt 0 -and -not $process.HasExited) {
            # Written aside, and the output read meanwhile, so a program that writes before it reads is not stuck.
            $write = $process.StandardInput.BaseStream.WriteAsync([byte[]]$_, 0, $_.Length)
            while (-not $write.IsCompleted -and -not $process.HasExited) {
                Read-Output 50
            }
            try { $process.StandardInput.BaseStream.Flush() } catch {}
        }
        Invoke-Drain 20 64
        $finished = $true
    } finally {
        if (-not $finished) { Stop-Tree }
    }
}
end {
    if ($state.over) { return }
    $finished = $false
    try {
        if ($Feed) { try { $process.StandardInput.BaseStream.Close() } catch {} }
        while (-not $state.over) {
            Invoke-Drain 100 64
        }
        $finished = $true
    } finally {
        if (-not $finished) { Stop-Tree }
    }
}
