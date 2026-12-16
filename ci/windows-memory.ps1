# Ordinary release processes on one Windows runner; no --check-package,
# forced trim/GC, global input, production profiles, or graphics cache flush.
$ErrorActionPreference = 'Stop'
if ($env:GITHUB_ACTIONS -ne 'true' -or !$env:RUNNER_TEMP -or !$IsWindows) {
    throw 'The isolated Windows runner is required for memory qualification.'
}
$baselineSha = '15c3973c44a4e8348d608b6152247814e794e54d79b4665cf367391d0d9882c9'
$baselineArtifact = '16891293596'
$baselineHash = 'de66debee8a2358a11439260cd641f5fb1a462198f15179d5903b4385e12ce8b'
$baselineExpiry = [DateTimeOffset]::Parse('2026-12-29T14:36:38Z')
$ciRoot = (New-Item -ItemType Directory -Path (Join-Path $env:RUNNER_TEMP ("pa-memory-" + [Guid]::NewGuid().ToString('N')))).FullName
$report = Join-Path $PWD.Path 'memory-windows.json'
$table = Join-Path $PWD.Path 'memory-windows.txt'
$rows = [Collections.Generic.List[object]]::new()
$runs = [Collections.Generic.List[object]]::new()
$stages = @('cold-main', 'cold-main+2s', 'tray+0s', 'tray+30s', 'tray+60s', 'rolan+1s', 'closed-5', 'closed-10', 'closed-20', 'post-cycles+10s')
$counterNames = @('workingSetMiB','privateWorkingSetMiB','privateCommitMiB','residentNonPrivateMiB','handles','threads')
$baselineAvailable = $false
$runFailure = $null

Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
using System.Text;

public static class PaMemoryProbe {
    public const uint WM_CLOSE = 0x10, WM_APP_TRAY = 0x800a, WM_LBUTTONDOWN = 0x201, WM_LBUTTONUP = 0x202,
        WM_LBUTTONDBLCLK = 0x203, NIN_SELECT = 0x400, NIN_KEYSELECT = 0x401;
    [UnmanagedFunctionPointer(CallingConvention.Winapi)]
    private delegate bool WindowProc(IntPtr hwnd, IntPtr arg);
    [DllImport("user32.dll")] private static extern bool EnumWindows(WindowProc visit, IntPtr arg);
    [DllImport("user32.dll")] private static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint pid);
    [DllImport("user32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    private static extern int GetWindowTextW(IntPtr hwnd, StringBuilder text, int cap);
    [DllImport("user32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)]
    private static extern int GetClassNameW(IntPtr hwnd, StringBuilder text, int cap);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool IsIconic(IntPtr hwnd);
    [DllImport("user32.dll", ExactSpelling=true)]
    private static extern bool PostMessageW(IntPtr hwnd, uint msg, UIntPtr w, IntPtr l);

    public static IntPtr Find(uint ownedPid, string value, bool byClass, bool visible) {
        IntPtr match=IntPtr.Zero;
        EnumWindows((hwnd,arg) => {
            GetWindowThreadProcessId(hwnd,out uint pid);
            if(pid!=ownedPid || (visible && !IsWindowVisible(hwnd))) return true;
            var s=new StringBuilder(200);
            int len=byClass?GetClassNameW(hwnd,s,s.Capacity):GetWindowTextW(hwnd,s,s.Capacity);
            if(len!=0 && s.ToString()==value){match=hwnd;return false;}
            return true;
        },IntPtr.Zero);
        return match;
    }

    public static void Signal(uint ownedPid, IntPtr hwnd, uint msg, ulong w, long l) {
        GetWindowThreadProcessId(hwnd,out uint pid);
        if(pid!=ownedPid || pid==0 || !PostMessageW(hwnd,msg,(UIntPtr)w,(IntPtr)l))
            throw new InvalidOperationException("Could not post to this disposable app's own HWND");
    }

    // Off-product harness: EX2 is optional and not present on Windows 10 1809.
    [StructLayout(LayoutKind.Sequential)]
    public struct Ex2 {
        public uint cb,faults;
        public UIntPtr peak,resident,pagedPeak,paged,nonPagedPeak,nonPaged,pagefile,pagefilePeak,privateCommit,privateResident;
        public ulong sharedCommit;
    }
    [DllImport("kernel32.dll",EntryPoint="K32GetProcessMemoryInfo",SetLastError=true)]
    private static extern bool GetProcessMemoryInfo(IntPtr process,ref Ex2 counters,uint len);

    public static bool TryCounters(IntPtr process,out Ex2 counters) {
        var size=(uint)Marshal.SizeOf<Ex2>();
        counters=new Ex2 { cb=size };
        return GetProcessMemoryInfo(process,ref counters,size) && counters.cb>=size &&
            counters.resident.ToUInt64()>0 && counters.privateCommit.ToUInt64()>0 &&
            counters.privateResident.ToUInt64()>0 && counters.privateResident.ToUInt64()<=counters.resident.ToUInt64();
    }
}
'@

function Read-Baseline {
    if ([DateTimeOffset]::UtcNow -ge $baselineExpiry) {
        Write-Host 'Pinned #22 archive has expired; collect candidate measurements without an A/B conclusion.'
        return $null
    }
    if (!$env:PA_MEMORY_ACTIONS_TOKEN) { throw 'Actions read access is required for the pinned baseline.' }
    $headers = @{ Authorization = "Bearer $env:PA_MEMORY_ACTIONS_TOKEN"; 'X-GitHub-Api-Version' = '2022-11-28' }
    $uri = 'https://api.github.com/repos/sky0458/pa-work-tools/actions/artifacts/' + $baselineArtifact
    $metadata = Invoke-RestMethod -Uri $uri -Headers $headers -TimeoutSec 50
    if ($metadata.expired -or $metadata.workflow_run.head_sha -ne $baselineSha -or $metadata.digest -ne "sha256:$baselineHash") {
        throw 'Pinned #22 artifact identity did not match.'
    }
    $zip = Join-Path $ciRoot 'baseline.zip'
    Invoke-WebRequest -Uri "$uri/zip" -Headers $headers -OutFile $zip -TimeoutSec 60
    if ((Get-FileHash -LiteralPath $zip -Algorithm SHA256).Hash.ToLowerInvariant() -ne $baselineHash) {
        throw 'Pinned #22 ZIP digest did not match.'
    }
    $dest = Join-Path $ciRoot 'baseline'
    Expand-Archive -LiteralPath $zip -DestinationPath $dest
    return (Resolve-Path -LiteralPath (Join-Path $dest 'pa-work-tools.exe')).Path
}

function Wait-State([Diagnostics.Process]$proc, [string]$why, [scriptblock]$condition) {
    $timer = [Diagnostics.Stopwatch]::StartNew()
    do {
        if ($proc.HasExited) { throw "$why : isolated application exited ($($proc.ExitCode))." }
        $value = & $condition
        if ($value -is [IntPtr]) {
            if ($value -ne [IntPtr]::Zero) { return $value }
        } elseif ($value) { return $value }
        Start-Sleep -Milliseconds 12
    } while ($timer.ElapsedMilliseconds -lt 9000)
    throw "$why : did not reach the verified HWND state within 9 seconds."
}
function Hold-Until([Diagnostics.Stopwatch]$timer,[int]$milliseconds) {
    while ($timer.ElapsedMilliseconds -lt $milliseconds) {
        Start-Sleep -Milliseconds ([Math]::Max(1,[Math]::Min(200,$milliseconds-$timer.ElapsedMilliseconds)))
    }
}
function Assert-WindowState([IntPtr]$workbenchWindow,[IntPtr]$panel,[bool]$wantHome,[bool]$wantPanel) {
    if ([PaMemoryProbe]::IsWindowVisible($workbenchWindow) -ne $wantHome -or
        [PaMemoryProbe]::IsIconic($workbenchWindow) -or
        [PaMemoryProbe]::IsWindowVisible($panel) -ne $wantPanel) {
        throw "Window state mismatch: expected Workbench=$wantHome and Rolan=$wantPanel."
    }
}
function Measure-Stage([Diagnostics.Process]$proc,[string]$variant,[int]$repeat,[string]$stage,
                       [double]$phaseMs,[bool]$workbenchVisible,[bool]$panel) {
    $proc.Refresh()
    if ($proc.HasExited) { throw "Isolated process exited at $stage." }
    $counters = [PaMemoryProbe+Ex2]::new()
    $extended = [PaMemoryProbe]::TryCounters($proc.Handle,[ref]$counters)
    if ($extended) {
        $resident = $counters.resident.ToUInt64()
        $privateResident = $counters.privateResident.ToUInt64()
        $commit = $counters.privateCommit.ToUInt64()
        $nonPrivate = [Math]::Round(($resident-$privateResident)/1MB,3)
        $sharedCommit = [Math]::Round($counters.sharedCommit/1MB,3)
    } else {
        $resident = $proc.WorkingSet64
        $privateResident = $null
        $commit = $proc.PrivateMemorySize64
        $nonPrivate = $null
        $sharedCommit = $null
    }
    $rows.Add([pscustomobject][ordered]@{
        variant=$variant; repeat=$repeat; stage=$stage; processAgeMs=[Math]::Round(([DateTime]::Now-$proc.StartTime).TotalMilliseconds)
        phaseMs=[Math]::Round($phaseMs); workbenchVisible=$workbenchVisible; rolanVisible=$panel; extendedCounters=$extended
        workingSetMiB=[Math]::Round($resident/1MB,3)
        privateWorkingSetMiB=$(if($null -ne $privateResident){[Math]::Round($privateResident/1MB,3)})
        privateCommitMiB=[Math]::Round($commit/1MB,3)
        residentNonPrivateMiB=$nonPrivate; sharedCommitMiB=$sharedCommit
        handles=$proc.HandleCount; threads=$proc.Threads.Count
        cumulativeCpuMs=[Math]::Round($proc.TotalProcessorTime.TotalMilliseconds,3)
    })
}

function Run-Variant([string]$variant,[string]$exe,[int]$repeat) {
    $runRoot = Join-Path $ciRoot "$variant-$repeat"
    $local = Join-Path $runRoot 'Local'
    $roaming = Join-Path $runRoot 'Roaming'
    $data = Join-Path $local 'io.github.sky0458.pa-work-tools/gpui-v2/Launcher'
    New-Item -ItemType Directory -Path $data,$roaming -Force | Out-Null
    $items = @(1..96 | ForEach-Object {
        @{ id="memory-item-$_"; name=('Synthetic tile {0:000}' -f $_); kind='url'; target="https://example.invalid/$_" }
    })
    $db = @{
        schemaVersion=1; platform='windows'; selectedGroup='memory-fixture'; lastWriteAt=0
        settings=@{ onboardingDone=$true; search=@{ searchInstalledApps=$false }; general=@{ fetchFavicons=$false; launchAtLogin=$false } }
        groups=@(@{id='memory-fixture';name='Synthetic';items=$items})
    }
    $db | ConvertTo-Json -Depth 9 -Compress | Set-Content -LiteralPath (Join-Path $data 'data.json') -Encoding utf8NoBOM
    $psi = [Diagnostics.ProcessStartInfo]::new($exe)
    $psi.UseShellExecute = $false
    $psi.WorkingDirectory = $runRoot
    $psi.Environment['LOCALAPPDATA'] = $local
    $psi.Environment['APPDATA'] = $roaming
    $start = [Diagnostics.Stopwatch]::StartNew()
    $proc = [Diagnostics.Process]::Start($psi)
    try {
        $id = [uint32]$proc.Id
        $workbenchWindow = Wait-State $proc "$variant initial visible Workbench" {
            [PaMemoryProbe]::Find($id,'PA Work Tools',$false,$true)
        }
        $startup = $start.Elapsed.TotalMilliseconds
        $panel = Wait-State $proc "$variant prewarmed launcher HWND" {
            [PaMemoryProbe]::Find($id,'Rolan · 快速启动台',$false,$false)
        }
        Assert-WindowState $workbenchWindow $panel $true $false
        Measure-Stage $proc $variant $repeat 'cold-main' $startup $true $false
        Hold-Until $start ([int]$startup + 2000)
        Assert-WindowState $workbenchWindow $panel $true $false
        Measure-Stage $proc $variant $repeat 'cold-main+2s' ($start.Elapsed.TotalMilliseconds-$startup) $true $false

        $tray = Wait-State $proc "$variant notification owner" {
            [PaMemoryProbe]::Find($id,'RolanTrayWindow',$true,$false)
        }
        [PaMemoryProbe]::Signal($id,$workbenchWindow,[PaMemoryProbe]::WM_CLOSE,0,0)
        $null = Wait-State $proc "$variant close Workbench to tray" {
            ![PaMemoryProbe]::IsWindowVisible($workbenchWindow) -and ![PaMemoryProbe]::IsIconic($workbenchWindow)
        }
        $idle = [Diagnostics.Stopwatch]::StartNew()
        foreach ($seconds in @(0,30,60)) {
            Hold-Until $idle ($seconds*1000)
            Assert-WindowState $workbenchWindow $panel $false $false
            Measure-Stage $proc $variant $repeat "tray+${seconds}s" $idle.Elapsed.TotalMilliseconds $false $false
        }

        # Hold the same launcher toggle/visibility workload across variants.
        # The legacy Shell delivers raw left-up for activation; v4 has its
        # separate keyboard activation. Candidate mouse left now opens Home.
        if ($variant -eq 'baseline') { $w=1; $l=[PaMemoryProbe]::WM_LBUTTONUP }
        else { $w=0; $l=(1 -shl 16) -bor [PaMemoryProbe]::NIN_KEYSELECT }
        $summon = [Diagnostics.Stopwatch]::StartNew()
        [PaMemoryProbe]::Signal($id,$tray,[PaMemoryProbe]::WM_APP_TRAY,$w,$l)
        $null = Wait-State $proc "$variant native tray launcher toggle" { [PaMemoryProbe]::IsWindowVisible($panel) }
        $summonMs = $summon.Elapsed.TotalMilliseconds
        $stay = [Diagnostics.Stopwatch]::StartNew()
        Hold-Until $stay 1000
        Assert-WindowState $workbenchWindow $panel $false $true
        Measure-Stage $proc $variant $repeat 'rolan+1s' $stay.Elapsed.TotalMilliseconds $false $true
        [PaMemoryProbe]::Signal($id,$panel,[PaMemoryProbe]::WM_CLOSE,0,0)
        $null = Wait-State $proc "$variant close first launcher" { ![PaMemoryProbe]::IsWindowVisible($panel) }

        for ($n=1; $n -le 20; $n++) {
            [PaMemoryProbe]::Signal($id,$tray,[PaMemoryProbe]::WM_APP_TRAY,$w,$l)
            $null = Wait-State $proc "$variant cycle $n reveal" { [PaMemoryProbe]::IsWindowVisible($panel) }
            Start-Sleep -Milliseconds 120 # expose several frames, not an invisible create/destroy loop
            Assert-WindowState $workbenchWindow $panel $false $true
            [PaMemoryProbe]::Signal($id,$panel,[PaMemoryProbe]::WM_CLOSE,0,0)
            $null = Wait-State $proc "$variant cycle $n close" { ![PaMemoryProbe]::IsWindowVisible($panel) }
            if ($n -in @(5,10,20)) {
                Assert-WindowState $workbenchWindow $panel $false $false
                Measure-Stage $proc $variant $repeat "closed-$n" 0 $false $false
            }
        }
        $post = [Diagnostics.Stopwatch]::StartNew()
        Hold-Until $post 10000
        Assert-WindowState $workbenchWindow $panel $false $false
        Measure-Stage $proc $variant $repeat 'post-cycles+10s' $post.Elapsed.TotalMilliseconds $false $false

        if ($variant -eq 'candidate') {
            # Outside all performance samples, assert the normal (not
            # --check-package) host routes a mouse click to Workbench.
            $prefix=1 -shl 16
            [PaMemoryProbe]::Signal($id,$tray,[PaMemoryProbe]::WM_APP_TRAY,0,($prefix -bor [PaMemoryProbe]::WM_LBUTTONDOWN))
            [PaMemoryProbe]::Signal($id,$tray,[PaMemoryProbe]::WM_APP_TRAY,0,($prefix -bor [PaMemoryProbe]::WM_LBUTTONUP))
            $null=Wait-State $proc 'regular-process left mouse activation' {[PaMemoryProbe]::IsWindowVisible($workbenchWindow)}
            foreach ($event in @([PaMemoryProbe]::NIN_SELECT,[PaMemoryProbe]::WM_LBUTTONDBLCLK,[PaMemoryProbe]::WM_LBUTTONUP,[PaMemoryProbe]::NIN_SELECT)) {
                [PaMemoryProbe]::Signal($id,$tray,[PaMemoryProbe]::WM_APP_TRAY,0,($prefix -bor $event))
            }
            Assert-WindowState $workbenchWindow $panel $true $false
            Write-Host 'Normal packaged process: default tray left opened Workbench only; second-press tail kept it shown'
        }
        $runs.Add([pscustomobject]@{variant=$variant;repeat=$repeat;startupFirstVisibleMs=[Math]::Round($startup,1);
            trayToFirstVisibleMs=[Math]::Round($summonMs,1)})
    } finally {
        # Only this CI-created process with disposable data, after the last
        # sample. Never kill Explorer and never trim or GC the sampled process.
        if (!$proc.HasExited) { $proc.Kill(); $proc.WaitForExit() }
        $proc.Dispose()
    }
}
function Median([object[]]$values) {
    $v = @($values | Where-Object { $null -ne $_ } | Sort-Object)
    if ($v.Count -eq 0) { return $null }
    $m = [int][Math]::Floor($v.Count/2)
    if ($v.Count % 2) { return $v[$m] }
    return [Math]::Round(($v[$m-1]+$v[$m])/2,3)
}

try {
    $baseline = Read-Baseline
    $candidate = (Resolve-Path -LiteralPath 'dist/pa-work-tools.exe').Path
    $baselineAvailable = $null -ne $baseline
    if ($baselineAvailable) {
        # AB then BA to reduce, not eliminate, shared file/font-cache bias.
        Run-Variant 'baseline' $baseline 1
        Run-Variant 'candidate' $candidate 1
        Run-Variant 'candidate' $candidate 2
        Run-Variant 'baseline' $baseline 2
    } else {
        Run-Variant 'candidate' $candidate 1
        Run-Variant 'candidate' $candidate 2
    }
} catch {
    $runFailure = 'Line {0}: {1}' -f $_.InvocationInfo.ScriptLineNumber, $_.Exception.Message
} finally {
    $summary = foreach ($stage in $stages) {
        foreach ($variant in @('baseline','candidate')) {
            $samples = @($rows.ToArray() | Where-Object { $_.stage -eq $stage -and $_.variant -eq $variant })
            if (!$samples.Count) { continue }
            $entry = [ordered]@{ variant=$variant; stage=$stage; count=$samples.Count }
            foreach ($counter in $counterNames) { $entry[$counter] = Median @($samples.$counter) }
            [pscustomobject]$entry
        }
    }
    [pscustomobject][ordered]@{
        runner=[Environment]::OSVersion.VersionString; runnerImage=$env:ImageOS; runnerImageVersion=$env:ImageVersion
        candidateSha=$env:GITHUB_SHA; pairedBaseline=$baselineAvailable; baselineSha=$baselineSha; baselineZipSha256=$baselineHash
        fixture='96 inert synthetic URL tiles; fresh regular process per repeat; only launcher enabled with default workbench settings; no scanners or favicon fetching'
        counterNotes='MiB. EX2 private working set optional. Working set includes shareable mapped pages; private commit is not resident RAM. Shared commit is separate from resident; these counters do not attribute DWM/GPU or DLL memory.'
        runs=$runs.ToArray(); samples=$rows.ToArray(); stageMedians=@($summary); failure=$runFailure
    } | ConvertTo-Json -Depth 8 | Set-Content -LiteralPath $report -Encoding utf8NoBOM
    @(
        'Windows same-runner paired process memory qualification (MiB; ABBA where pinned archive available)'
        ('Image: ' + [Environment]::OSVersion.VersionString)
        ('Failure: ' + $runFailure)
        ($runs.ToArray() | Format-Table -AutoSize | Out-String -Width 200)
        ($summary | Format-Table -AutoSize | Out-String -Width 240)
        'Process-cold first visible sample: OS file/font caches are not flushed. post-cycles does not include artificial trim.'
        'The Win10 1809 real device, physical input and actual Explorer overflow behavior are outside this hosted measurement.'
    ) | Set-Content -LiteralPath $table -Encoding utf8NoBOM
    Get-Content -LiteralPath $table
    Remove-Item -LiteralPath $ciRoot -Force -Recurse
}
if ($runFailure) { throw "Memory qualification did not complete: $runFailure" }
