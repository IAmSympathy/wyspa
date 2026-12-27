param([string]$branch)
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l,t,r,b; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, IntPtr e);
}
"@
[void][W]::SetProcessDPIAware()
$script:bad = @()
function Check($ok, $what) { "$(if ($ok) {'ok  '} else {'FAIL'}) $what"; if (-not $ok) { $script:bad += $what } }
function Alive { [bool](Get-Process wyspa -ErrorAction SilentlyContinue) }
function Go($x, $y) { [void][W]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 30 }
function Seen { [W]::IsWindowVisible($script:h) }
function Hover { for ($k = 0; $k -lt 30; $k++) { Go ($script:cx + $k % 2) ($script:r.t + 2); Start-Sleep -Milliseconds 40 } }
function Start-It($name, $config) {
  $env:WYSPA_DATA = "$PWD\d-$name"; mkdir $env:WYSPA_DATA | Out-Null
  $config | Set-Content "$env:WYSPA_DATA\config.toml"
  Go 5 700
  Start-Process "target\debug\wyspa.exe"; Start-Sleep 5
  $script:h = [W]::FindWindowW("WyspaIsland", [NullString]::Value)
  $rr = New-Object W+R; [void][W]::GetWindowRect($script:h, [ref]$rr); $script:r = $rr
  $script:cx = [int](($rr.l + $rr.r) / 2)
  "== $name window $($rr.l),$($rr.t) $($rr.r - $rr.l)x$($rr.b - $rr.t)"
}
function Stop-It { & "target\debug\wyspa.exe" --quit; Start-Sleep 3; Get-Process wyspa -ErrorAction SilentlyContinue | Stop-Process -Force }
# Lifts the open island by its grip and lets it go at the top of the screen.
function Push {
  $gy = $script:r.t + 260 - 7
  Go $script:cx $gy; [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 60
  for ($y = $gy; $y -gt $gy - 150; $y -= 15) { Go $script:cx $y }
  [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 100
}
$all = "panels_version = 9`n"
Start-It "plain" $all
Check (Alive) "starts"
Check (Seen) "the closed island is seen"
Hover; Start-Sleep -Milliseconds 800
for ($k = 0; $k -lt 20; $k++) { Go ($cx + $k % 2) ($r.t + 20); [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 150 }
Check (Alive) "goes through its tabs"
Go 5 700; Start-Sleep 2
Check ((Alive) -and (Seen)) "closes and stays on the screen"
Stop-It
if ($branch -eq "always-hide-island") {
  Start-It "hidden" "$all[island]`nalways_hide = true`n"
  Check (-not (Seen)) "always hidden: the closed island isn't seen"
  Hover; Check (Seen) "the pointer opens it"
  Start-Sleep 1
  $t = [Diagnostics.Stopwatch]::StartNew(); [void][W]::SetCursorPos(5, 700)
  while ((Seen) -and $t.ElapsedMilliseconds -lt 8000) { Start-Sleep -Milliseconds 5 }
  "hidden $($t.ElapsedMilliseconds) ms after the pointer left (350 ms wait included)"
  Check ($t.ElapsedMilliseconds -gt 700 -and $t.ElapsedMilliseconds -lt 6000) "it finishes closing before it goes"
  Start-Sleep 1; Hover; Start-Sleep 1; Check (Seen) "opens again"
  Push; Go 5 700; Start-Sleep 4
  Check (-not (Seen)) "pushed up it closes"
  "pushed.json: $(Get-Content $env:WYSPA_DATA\pushed.json -ErrorAction SilentlyContinue)"
  Hover; Check (Seen) "and the pointer still opens it"
  Stop-It
  Start-It "pushed" $all
  Hover; Start-Sleep 1; Push; Go 5 700; Start-Sleep 3
  Check ("$(Get-Content $env:WYSPA_DATA\pushed.json -ErrorAction SilentlyContinue)" -match "true") "without the option it is pushed away as in 0.2.0"
  Stop-It
}
if ($bad.Count) { "failed: $($bad -join '; ')"; exit 1 }
