$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Path dist | Out-Null
Copy-Item target/release/pa-work-tools.exe dist/
Copy-Item README.md,docs/*.txt,docs/*.md,Cargo.lock dist/
$exe = (Resolve-Path dist/pa-work-tools.exe).Path
$env:PA_ROLAN_QUALIFICATION_PEER = (Resolve-Path target/release/pa-native-probe.exe).Path
$smoke = Start-Process -FilePath $exe -WorkingDirectory (Resolve-Path dist).Path -ArgumentList '--check-package' -PassThru
# A separate CI-only observer cannot hold the shipping process timeout.
# Do not grant extra access or use a desktop grab if composition is unsupported.
$views = Start-ThreadJob -ArgumentList $PWD.Path,$smoke.Id -ScriptBlock {
    param($repo, $processId)
    Set-Location -LiteralPath $repo
    . ./ci/isolated_views.ps1
    $app = Get-Process -Id $processId -ErrorAction SilentlyContinue
    if ($null -ne $app) { Watch-IsolatedViews $app }
}
$finished = $smoke.WaitForExit(60000)
if (!$finished) { $smoke.Kill(); $smoke.WaitForExit() }
if (Wait-Job $views -Timeout 4) { Receive-Job $views -ErrorAction Continue }
else { Write-Warning 'Isolated client print was unavailable; visual review is outstanding' }
if (Test-Path dist/desktop-smoke.txt) {
    Move-Item dist/desktop-smoke.txt .
    Get-Content desktop-smoke.txt
}
if (!$finished) { throw 'Desktop smoke timed out' }
if ($smoke.ExitCode -ne 0) { throw "Application entry point failed: $($smoke.ExitCode)" }
if (!(Test-Path desktop-smoke.txt)) { throw 'Application did not produce a smoke report' }
if (!(Select-String -Path desktop-smoke.txt -Pattern 'GPUI desktop lifecycle completed' -Quiet)) { throw 'GPUI smoke did not finish' }
if (@(Select-String -Path desktop-smoke.txt -SimpleMatch -Pattern 'dispatch_to_visible_and_focus_requested_us=').Count -ne 31) { throw 'Missing summon probes' }
if (@(Select-String -Path desktop-smoke.txt -SimpleMatch -Pattern 'gpui_synthetic_character_and_search_us=').Count -ne 31) { throw 'Missing GPUI input samples' }
foreach ($probe in @('Workbench first-visible caption:', 'Workbench Field:', 'Workbench launcher grid:', 'RDP ball click:', 'Native tray Quit:', 'Rolan Alt reorder:', 'Native notification-area v4:', 'Native tray single-click:', 'Rolan R: real Win32 clicks','Rolan context menu: actual right-click','Rolan feedback: actual drop','Rolan pin: actual toolbar click','Rolan Ctrl hold/release','Rolan cold caption:', 'Rolan single registered shortcut:', 'Rolan hotkey configuration:')) {
    if (!(Select-String -Path desktop-smoke.txt -SimpleMatch -Pattern $probe -Quiet)) { throw "Missing native package regression: $probe" }
}
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
Write-Host "PA package exe SHA256=$hash"
"$hash  pa-work-tools.exe" | Set-Content dist/SHA256SUMS -Encoding ascii
