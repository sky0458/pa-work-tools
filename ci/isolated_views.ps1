# The companion only asks Windows to print named client areas belonging to the
# freshly launched, isolated --check-package process. Never copy the desktop,
# enumerate unrelated windows or fall back to a screen grab.
Add-Type -AssemblyName System.Drawing
Add-Type -TypeDefinition @'
using System;
using System.Runtime.InteropServices;
public static class IsolatedView
{
    [StructLayout(LayoutKind.Sequential)] public struct Rect { public int left, top, right, bottom; }
    [DllImport("user32.dll", CharSet=CharSet.Unicode, ExactSpelling=true)] public static extern IntPtr FindWindowW(IntPtr cls, string title);
    [DllImport("user32.dll")] public static extern uint GetWindowThreadProcessId(IntPtr hwnd, out uint owner);
    [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr hwnd);
    [DllImport("user32.dll")] public static extern bool GetClientRect(IntPtr hwnd, out Rect rect);
    [DllImport("user32.dll")] public static extern bool PrintWindow(IntPtr hwnd, IntPtr dst, uint flags);
    public static bool Owns(IntPtr hwnd, uint processId)
    {
        uint owner;
        return hwnd != IntPtr.Zero && GetWindowThreadProcessId(hwnd, out owner) != 0 &&
               owner == processId && IsWindowVisible(hwnd);
    }
}
'@

function Save-IsolatedView([System.Diagnostics.Process] $Process, [string] $Name) {
    if ($Process.HasExited) { return $false }
    $handle = [IsolatedView]::FindWindowW([IntPtr]::Zero, "PA isolated view: $Name")
    if (![IsolatedView]::Owns($handle, $Process.Id)) { return $false }
    Start-Sleep -Milliseconds 80
    $rect = [IsolatedView+Rect]::new()
    if (![IsolatedView]::GetClientRect($handle, [ref]$rect)) { return $false }
    $w = $rect.right; $h = $rect.bottom
    if ($w -lt 32 -or $h -lt 32 -or $w -gt 4096 -or $h -gt 3072) { return $false }
    $bitmap = [System.Drawing.Bitmap]::new($w, $h, [System.Drawing.Imaging.PixelFormat]::Format24bppRgb)
    try {
        $graphics = [System.Drawing.Graphics]::FromImage($bitmap)
        try {
            $dc = $graphics.GetHdc()
            try {
                if ($Process.HasExited -or ![IsolatedView]::Owns($handle, $Process.Id)) { return $false }
                # PW_CLIENTONLY. A DirectComposition surface may not service WM_PRINT.
                if (![IsolatedView]::PrintWindow($handle, $dc, 1)) { return $false }
            } finally { $graphics.ReleaseHdc($dc) }
        } finally { $graphics.Dispose() }
        if ($Process.HasExited -or ![IsolatedView]::Owns($handle, $Process.Id) -or
            $handle -ne [IsolatedView]::FindWindowW([IntPtr]::Zero, "PA isolated view: $Name")) { return $false }
        $colors = [System.Collections.Generic.HashSet[int]]::new()
        for ($y=0; $y -lt $h -and $colors.Count -lt 16; $y+=3) {
            for ($x=0; $x -lt $w -and $colors.Count -lt 16; $x+=3) {
                $null = $colors.Add($bitmap.GetPixel($x,$y).ToArgb())
            }
        }
        if ($colors.Count -lt 16) { return $false }
        $bitmap.Save((Join-Path $PWD "isolated-views/$Name.png"), [System.Drawing.Imaging.ImageFormat]::Png)
        return $true
    } finally { $bitmap.Dispose() }
}

function Watch-IsolatedViews([System.Diagnostics.Process] $Process) {
    $Clock = [Diagnostics.Stopwatch]::StartNew()
    New-Item -ItemType Directory -Path isolated-views | Out-Null
    $views = @('settings','remote','wheel','power','workbench-launcher','rolan-search','rolan-browse')
    $found = @{}
    while (!$Process.HasExited -and $Clock.ElapsedMilliseconds -lt 58000 -and $found.Count -lt $views.Count) {
        foreach ($name in $views) {
            if (!$found.ContainsKey($name) -and (Save-IsolatedView $Process $name)) { $found[$name]=$true }
        }
        Start-Sleep -Milliseconds 25
    }
    foreach ($name in $views) {
        if ($found.ContainsKey($name)) { Write-Output "Own client print: $name (review required)" }
        else { Write-Warning "No reliable client rendering for $name; not visually verified" }
    }
}
