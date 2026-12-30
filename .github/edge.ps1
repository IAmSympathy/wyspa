param($code)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct P { public int x,y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorPos(out P p);
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
}
"@
[void][W]::SetProcessDPIAware()
$cx = [int]([W]::GetSystemMetrics(0) / 2)
$env:WYSPA_DATA = "$PWD\d-edge"; mkdir $env:WYSPA_DATA | Out-Null
"panels_version = 3`n[island]`nalways_hide = true`n" | Set-Content "$env:WYSPA_DATA\config.toml"
[void][W]::SetCursorPos($cx, 500)
$exe = "target\debug\wyspa.exe"
Start-Process $exe; Start-Sleep 8
$h = [W]::FindWindowW("WyspaIsland", [NullString]::Value)
$bad = 0
# x offset from the middle, y, whether it should open with the new code
foreach ($c in @(0,500,$false), @(0,25,$false), @(0,15,$false), @(0,4,$false), @(0,0,$true), @(80,0,$true), @(300,0,$false)) {
  [void][W]::SetCursorPos($cx, 500); Start-Sleep -Milliseconds 4500
  $before = [W]::IsWindowVisible($h)
  [void][W]::SetCursorPos($cx + $c[0], $c[1]); Start-Sleep -Milliseconds 1500
  $p = New-Object W+P; [void][W]::GetCursorPos([ref]$p)
  $open = [W]::IsWindowVisible($h)
  $ok = (-not $before) -and ($open -eq $c[2]); if (-not $ok) { $bad++ }
  "$code pointer $($p.x),$($p.y): shown before $before, after $open, as wanted $ok"
}
& $exe --quit; Start-Sleep 2
"window $h, not as wanted: $bad"
if ($h -eq [IntPtr]::Zero -or ($code -eq "new" -and $bad)) { exit 1 }
exit 0
