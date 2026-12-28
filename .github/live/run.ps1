$ProgressPreference = "SilentlyContinue"
$t = "$env:RUNNER_TEMP\live"; mkdir $t -Force | Out-Null
Invoke-WebRequest "https://github.com/zen-browser/desktop/releases/latest/download/zen.installer.exe" -OutFile "$t\zen.exe"
Start-Process "$t\zen.exe" -ArgumentList "/S" -Wait
$zen = "C:\Program Files\Zen Browser\zen.exe"
$yt = "https://www.youtube.com/watch?v=dQw4w9WgXcQ"; $other = "https://www.wikipedia.org/"
$cases = [ordered]@{
  "plain"     = @("$yt|$other", @())
  "behind"    = @("$other|$yt", @())
  "compact"   = @("$yt|$other", @('"zen.view.compact.enable-at-startup", true', '"zen.view.compact.hide-tabbar", true', '"zen.view.compact.hide-toolbar", true'))
  "compact-behind" = @("$other|$yt", @('"zen.view.compact.enable-at-startup", true', '"zen.view.compact.hide-tabbar", true', '"zen.view.compact.hide-toolbar", true'))
  "collapsed" = @("$other|$yt", @('"zen.view.sidebar-expanded", false'))
  "toolbars"  = @("$yt|$other", @('"zen.view.use-single-toolbar", false'))
}
foreach ($c in $cases.Keys) {
  $p = "$t\p-$c"; mkdir $p -Force | Out-Null
  @('"media.autoplay.default", 0', '"media.autoplay.blocking_policy", 0', '"zen.welcome-screen.seen", true', '"browser.aboutwelcome.enabled", false', '"browser.shell.checkDefaultBrowser", false',
    '"datareporting.policy.dataSubmissionEnabled", false', '"browser.startup.homepage_override.mstone", "ignore"', '"browser.startup.page", 1', ('"browser.startup.homepage", "' + $cases[$c][0] + '"')) + $cases[$c][1] | ForEach-Object { "user_pref($_);" } | Set-Content "$p\user.js"
  Start-Process $zen -ArgumentList "-no-remote", "-profile", $p
  Start-Sleep 22
  "######## $c"
  Get-Process zen | Where-Object MainWindowTitle | ForEach-Object MainWindowTitle
  cargo test --locked live_tabs -- --ignored --nocapture --test-threads 1 2>$null
  Get-Process zen | Stop-Process -Force; Start-Sleep 2
}
