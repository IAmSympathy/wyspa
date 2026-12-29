param($part)
Add-Type -AssemblyName System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l,t,r,b; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern int GetSystemMetrics(int i);
  [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, IntPtr e);
}
"@
[void][W]::SetProcessDPIAware()
$sw = [W]::GetSystemMetrics(0); $sh = [W]::GetSystemMetrics(1); $cx = [int]($sw / 2)
"screen ${sw}x$sh"
$exe = "target\debug\wyspa.exe"
function Size { $r = New-Object W+R; [void][W]::GetWindowRect($script:h, [ref]$r); "$($r.l),$($r.t) $($r.r-$r.l)x$($r.b-$r.t)" }
function Point($x, $y) { [void][W]::SetCursorPos($x, $y); Start-Sleep -Milliseconds 25 }
function Glide($y0, $y1) { $n = 20; for ($k = 0; $k -le $n; $k++) { Point ($cx + $k % 2) ([int]($y0 + ($y1 - $y0) * $k / $n)) } }
function Down { [W]::mouse_event(2, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 60 }
function Up { [W]::mouse_event(4, 0, 0, 0, [IntPtr]::Zero); Start-Sleep -Milliseconds 700 }
function Open { for ($k = 0; $k -lt 15; $k++) { Point ($cx + $k % 2) 8 }; Start-Sleep -Milliseconds 900 }
function Leave { Point 5 ($sh - 100); Start-Sleep -Milliseconds 4500 }
function Shot($name) {
  $b = New-Object Drawing.Bitmap $sw, $sh; $g = [Drawing.Graphics]::FromImage($b); $g.CopyFromScreen(0, 0, 0, 0, $b.Size)
  $m = New-Object IO.MemoryStream; $enc = [Drawing.Imaging.ImageCodecInfo]::GetImageEncoders() | ? MimeType -eq "image/jpeg"
  $p = New-Object Drawing.Imaging.EncoderParameters 1; $p.Param[0] = New-Object Drawing.Imaging.EncoderParameter ([Drawing.Imaging.Encoder]::Quality), 70L
  $b.Save($m, $enc, $p); $s = [Convert]::ToBase64String($m.ToArray())
  for ($i = 0; $i -lt $s.Length; $i += 4000) { "IMG $name " + $s.Substring($i, [Math]::Min(4000, $s.Length - $i)) }
}
function Start-It($name, $toml) {
  $env:WYSPA_DATA = "$PWD\d-$name"; mkdir $env:WYSPA_DATA | Out-Null
  $toml | Set-Content "$env:WYSPA_DATA\config.toml"
  Point 5 ($sh - 100)
  Start-Process $exe; Start-Sleep 5
  $script:h = [W]::FindWindowW("WyspaIsland", [NullString]::Value)
}
function Stop-It { & $exe --quit; Start-Sleep 3; Get-Process wyspa -ErrorAction SilentlyContinue | Stop-Process -Force }


$base = "panels = [""clock"", ""files""]`npanels_version = 3`n[island]`n"
if ($part -eq "grip") {
Start-It "grip" $base
Shot "default"
Open; "open: $(Size)"
Point $cx 253; Down; Glide 253 700; Up; "pulled as far as it goes (400 wanted): $(Size)"; Shot "highest"
Start-Sleep -Milliseconds 200; "just let go: $(Size)"; Leave; "closed after it (260 wanted): $(Size)"
Open; "opened again (260 wanted): $(Size)"
Stop-It
} else {
$big = $base + "collapsed_w = 500`ncollapsed_h = 44`n"
Start-It "clock" $big; Shot "clock"; Stop-It
Start-It "line" ($big + "idle = ""line""`n"); Shot "line"; Stop-It
Add-Type 'using System; using System.Runtime.InteropServices; public static class V { [DllImport("user32.dll")] public static extern bool IsWindowVisible(IntPtr h); }'
Start-It "hide" ($big + "always_hide = true`n"); Shot "hide"
foreach ($at in @(0,0,"yes"), @(0,40,"yes"), @(-240,40,"yes"), @(240,40,"yes"), @(0,55,"no"), @(-260,20,"no")) {
  for ($k = 0; $k -lt 30; $k++) { Point ($cx + $at[0] + $k % 2) $at[1] }
  Start-Sleep -Milliseconds 500
  "pointer $($at[0]),$($at[1]) opens it: $([V]::IsWindowVisible($h)) (wanted $($at[2]))"
  Point 5 ($sh - 100); Start-Sleep -Milliseconds 3500
}
Stop-It
}
exit 0
