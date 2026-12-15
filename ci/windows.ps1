$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Path dist | Out-Null
Copy-Item target/release/pa-work-tools.exe dist/
Copy-Item README.md,docs/*.txt,docs/*.md,Cargo.lock dist/
$exe = (Resolve-Path dist/pa-work-tools.exe).Path
$smoke = Start-Process -FilePath $exe -WorkingDirectory (Resolve-Path dist).Path -ArgumentList '--check-package' -PassThru
$finished = $smoke.WaitForExit(60000)
if (!$finished) { $smoke.Kill(); $smoke.WaitForExit() }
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
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  pa-work-tools.exe" | Set-Content dist/SHA256SUMS -Encoding ascii
