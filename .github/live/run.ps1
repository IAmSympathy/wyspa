$ProgressPreference = "SilentlyContinue"
$t = "$env:RUNNER_TEMP\live"; mkdir $t -Force | Out-Null
Invoke-WebRequest "https://github.com/zen-browser/desktop/releases/latest/download/zen.installer.exe" -OutFile "$t\zen.exe"
Start-Process "$t\zen.exe" -ArgumentList "/S" -Wait
$zen = "C:\Program Files\Zen Browser\zen.exe"
$yt = "https://www.youtube.com/watch?v=dQw4w9WgXcQ"; $other = "https://www.wikipedia.org/"
$hide = @('"zen.view.compact.enable-at-startup", true', '"zen.view.compact.hide-tabbar", true')
$cases = [ordered]@{ "behind" = @("$yt|https://example.com/", @()); "compact-behind" = @("$yt|https://example.com/", $hide) }
$sh = New-Object -ComObject WScript.Shell
foreach ($c in $cases.Keys) {
  $p = "$t\p-$c"; mkdir $p -Force | Out-Null
  @('"media.autoplay.default", 0', '"media.autoplay.blocking_policy", 0', '"zen.welcome-screen.seen", true', '"browser.aboutwelcome.enabled", false', '"browser.shell.checkDefaultBrowser", false',
    '"datareporting.policy.dataSubmissionEnabled", false', '"browser.startup.homepage_override.mstone", "ignore"', '"browser.startup.page", 1', ('"browser.startup.homepage", "' + $cases[$c][0] + '"')) + $cases[$c][1] | ForEach-Object { "user_pref($_);" } | Set-Content "$p\user.js"
  Start-Process $zen -ArgumentList "-no-remote", "-profile", $p
  Start-Sleep 22
  "######## $c"
  # The song plays, then the other tab comes to the front.
  $id = (Get-Process zen | Where-Object MainWindowTitle | Select-Object -First 1).Id
  "activated: $($sh.AppActivate($id))"; Start-Sleep 1; 
  foreach ($k in "^{TAB}", "^{PGDN}", "^2", "^{TAB}", "^{PGDN}", "^2") {
    $now = (Get-Process zen | Where-Object MainWindowTitle | Select-Object -First 1).MainWindowTitle
    "title: $now"
    if ($now -notmatch "Rick") { break }
    [void]$sh.AppActivate($id); Start-Sleep 1; $sh.SendKeys($k); Start-Sleep 4
  }
  Get-Process zen | Where-Object MainWindowTitle | ForEach-Object MainWindowTitle
  cargo test --locked live_tabs -- --ignored --nocapture --test-threads 1 2>$null
  Get-Process zen | Stop-Process -Force; Start-Sleep 2
}
