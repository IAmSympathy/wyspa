param([string]$mode)
Add-Type -AssemblyName System.Windows.Forms, System.Drawing
Add-Type @"
using System; using System.Runtime.InteropServices;
public static class W {
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, IntPtr e);
}
"@
[void][W]::SetProcessDPIAware()
$b = [System.Windows.Forms.Screen]::PrimaryScreen.Bounds
function Shot($name) {
  $bmp = New-Object Drawing.Bitmap 480, 100
  $g = [Drawing.Graphics]::FromImage($bmp)
  $g.CopyFromScreen([int](($b.Width - 480) / 2), 0, 0, 0, $bmp.Size)
  $m = New-Object IO.MemoryStream; $bmp.Save($m, [Drawing.Imaging.ImageFormat]::Png)
  "PNG $name " + [Convert]::ToBase64String($m.ToArray())
}
$env:WYSPA_DATA = "$PWD\d"; mkdir $env:WYSPA_DATA | Out-Null
"[health]`nwater = true`nwater_min = 1`neyes = true`neyes_min = 1`nsound = true`nshow_s = 20`n[island]`nhide_in_fullscreen = true`n" | Set-Content "$env:WYSPA_DATA\config.toml"
if ($mode -eq "over") { Add-Content "$env:WYSPA_DATA\config.toml" "[popups]`nover_fullscreen = true" }
if ($mode -ne "desktop") {
  $f = New-Object Windows.Forms.Form
  $f.FormBorderStyle = "None"; $f.StartPosition = "Manual"; $f.Bounds = $b; $f.BackColor = "DarkGreen"
  $f.Show(); $f.Activate(); [Windows.Forms.Application]::DoEvents()
}
Start-Process target\debug\wyspa.exe
$t = [Diagnostics.Stopwatch]::StartNew()
$end = if ($mode -eq "game") { 84 } else { 96 }
$next = 50
while ($t.Elapsed.TotalSeconds -lt $end) {
  [W]::mouse_event(1, 0, (1, -1)[[int]($t.Elapsed.TotalSeconds) % 2], 0, [IntPtr]::Zero)
  [Windows.Forms.Application]::DoEvents(); Start-Sleep -Milliseconds 500
  if ($t.Elapsed.TotalSeconds -ge $next) { Shot "$mode-$next"; $next += 6 }
}
if ($mode -eq "game") { $f.Close(); [Windows.Forms.Application]::DoEvents(); foreach ($k in 2, 4, 6) { Start-Sleep 2; Shot "game-closed-$k" } }
"alive: $([bool](Get-Process wyspa -ErrorAction SilentlyContinue))"
target\debug\wyspa.exe --quit
