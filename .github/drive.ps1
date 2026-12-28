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

if ($part -eq "grip") {
Start-It "grip" "panels = [""clock"", ""files"", ""taskmgr"", ""calendar"", ""controls"", ""todo""]`npanels_version = 3`n"
"closed at first: $(Size)"
Open; "open: $(Size)"; Shot "open"
Point $cx 253; Down; Glide 253 553; "while pulled: $(Size)"; Shot "pulling"; Up
"pulled 300 down: $(Size)"; Shot "pulled"
foreach ($k in 1..5) { Point ($cx + 40) 16; [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 900; Shot "tab$k" }
Leave; "closed after it: $(Size)"; Shot "closed"
Open; "opened again (260 wanted): $(Size)"; Shot "again"
Point $cx 253; Down; Glide 253 223; Up; "pulled 30 up (230 wanted): $(Size)"
Point $cx 223; Down; Glide 223 173; Up; "pulled past the lowest (200 wanted): $(Size)"; Shot "lowest"
Point $cx 193; Down; Glide 193 ($sh - 2); Up; "pulled to the end: $(Size)"; Shot "highest"
Start-Sleep 2; "2 s later, the pointer still below it: $(Size)"; Shot "held"
Start-Sleep 7; "9 s later: $(Size)"; Shot "gone"
Open; Point $cx 253; Down; Glide 253 100; Up; Start-Sleep 4; "pushed away: $(Size)"; Shot "pushed"
"pushed.json: $(Get-Content "$env:WYSPA_DATA\pushed.json" -ErrorAction SilentlyContinue)"
"alive: $([bool](Get-Process wyspa -ErrorAction SilentlyContinue))"
Stop-It
} else {
Start-It "wide" "panels = [""clock""]`npanels_version = 3`n[island]`ncollapsed_w = 700`nexpanded_w = 700`nidle = ""pill""`n"
Shot "wide"
& $exe --settings; Start-Sleep 4; Point 174 250; Down; Up; Point 700 500; 1..5 | % { [W]::mouse_event(0x800, 0, 0, -120, [IntPtr]::Zero); Start-Sleep -Milliseconds 150 }; Start-Sleep 1; Shot "settings"
"alive: $([bool](Get-Process wyspa -ErrorAction SilentlyContinue))"
Stop-It
}
Get-ChildItem -Recurse d-* -Filter *.log | % { "== $_"; Get-Content $_ | select -Last 30 }
exit 0
