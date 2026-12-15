$ErrorActionPreference = 'Stop'
New-Item -ItemType Directory -Path dist | Out-Null
Copy-Item target/release/pa-work-tools.exe dist/
Copy-Item README.md,docs/*.txt,docs/*.md,Cargo.lock dist/
$exe = (Resolve-Path dist/pa-work-tools.exe).Path
$smoke = Start-Process -FilePath $exe -ArgumentList '--check-package' -Wait -PassThru
if ($smoke.ExitCode -ne 0) { throw "Application entry point failed: $($smoke.ExitCode)" }
$hash = (Get-FileHash $exe -Algorithm SHA256).Hash.ToLowerInvariant()
"$hash  pa-work-tools.exe" | Set-Content dist/SHA256SUMS -Encoding ascii
