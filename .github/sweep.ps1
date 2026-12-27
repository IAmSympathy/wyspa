Add-Type @"
using System; using System.Text; using System.Runtime.InteropServices;
public static class W {
  [StructLayout(LayoutKind.Sequential)] public struct R { public int l,t,r,b; }
  [StructLayout(LayoutKind.Sequential)] public struct CI { public int size, flags; public IntPtr cur; public int x,y; }
  [DllImport("user32.dll", CharSet=CharSet.Unicode)] public static extern IntPtr FindWindowW(string c, string t);
  [DllImport("user32.dll")] public static extern bool GetWindowRect(IntPtr h, out R r);
  [DllImport("user32.dll")] public static extern bool SetCursorPos(int x, int y);
  [DllImport("user32.dll")] public static extern bool GetCursorInfo(ref CI c);
  [DllImport("user32.dll")] public static extern IntPtr LoadCursorW(IntPtr i, IntPtr n);
  [DllImport("user32.dll")] public static extern bool SetProcessDPIAware();
  [DllImport("user32.dll")] public static extern void mouse_event(int f, int x, int y, int d, IntPtr e);
  public static char At(int x, int y) {
    SetCursorPos(x, y); System.Threading.Thread.Sleep(12);
    var c = new CI(); c.size = Marshal.SizeOf(c); GetCursorInfo(ref c);
    if (c.cur == LoadCursorW(IntPtr.Zero, (IntPtr)32512)) return '.';
    if (c.cur == LoadCursorW(IntPtr.Zero, (IntPtr)32649)) return 'H';
    if (c.cur == LoadCursorW(IntPtr.Zero, (IntPtr)32513)) return 'I';
    return '?';
  }
  public static void Map(string name, IntPtr h, int dx, int dy) {
    R r; GetWindowRect(h, out r);
    Console.WriteLine("== " + name + " " + r.l + "," + r.t + " " + (r.r-r.l) + "x" + (r.b-r.t));
    for (int y = r.t + 3; y < r.b; y += dy) {
      var s = new StringBuilder();
      for (int x = r.l + 3; x < r.r; x += dx) s.Append(At(x, y));
      Console.WriteLine(s);
    }
  }
}
"@
[void][W]::SetProcessDPIAware()
$exe = "target\debug\wyspa.exe"
foreach ($tab in "notes","search","widgets","todo","controls") {
  $env:WYSPA_DATA = "$PWD\d-$tab"; mkdir $env:WYSPA_DATA | Out-Null
  "panels = [""$tab"", ""music""]`npanels_version = 3`n" | Set-Content "$env:WYSPA_DATA\config.toml"
  Start-Process $exe; Start-Sleep 5
  $h = [W]::FindWindowW("WyspaIsland", [NullString]::Value)
  $r = New-Object W+R; [void][W]::GetWindowRect($h, [ref]$r)
  "alive: $([bool](Get-Process wyspa -ErrorAction SilentlyContinue)) window: $h"
  "closed: $($r.l),$($r.t) $($r.r - $r.l)x$($r.b - $r.t)"
  $cx = [int](($r.l + $r.r) / 2)
  for ($k = 0; $k -lt 15; $k++) { [void][W]::SetCursorPos($cx + $k % 2, $r.t + 4); Start-Sleep -Milliseconds 100 }
  [W]::Map($tab, $h, 7, 12)
  if ($tab -eq "notes") {
    & $exe --settings; Start-Sleep 4
    [W]::Map("settings", [W]::FindWindowW("WyspaIslandSettings", [NullString]::Value), 9, 16)
  }
  & $exe --quit; Start-Sleep 4
  Get-Process wyspa -ErrorAction SilentlyContinue | Stop-Process -Force
}
