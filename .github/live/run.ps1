$ProgressPreference = "SilentlyContinue"
$t = "$env:RUNNER_TEMP\live"; mkdir $t -Force | Out-Null
Invoke-WebRequest "https://github.com/zen-browser/desktop/releases/latest/download/zen.installer.exe" -OutFile "$t\zen.exe"
Start-Process "$t\zen.exe" -ArgumentList "/S" -Wait
$zen = "C:\Program Files\Zen Browser\zen.exe"; $fox = "C:\Program Files\Mozilla Firefox\firefox.exe"
foreach ($e in $zen, $fox) { "$e $(Test-Path $e) $((Get-Item $e -ErrorAction SilentlyContinue).VersionInfo.ProductVersion)" }
Get-CimInstance Win32_SoundDevice | Select-Object Name, Status | Format-Table
Start-Process python -ArgumentList ".github\live\page.py", "$t\www" -WindowStyle Hidden
foreach ($n in "zen", "fox") {
  mkdir "$t\p-$n" -Force | Out-Null
  @('user_pref("media.autoplay.default", 0);', 'user_pref("media.autoplay.blocking_policy", 0);', 'user_pref("zen.welcome-screen.seen", true);', 'user_pref("browser.aboutwelcome.enabled", false);',
    'user_pref("browser.shell.checkDefaultBrowser", false);', 'user_pref("datareporting.policy.dataSubmissionEnabled", false);', 'user_pref("browser.startup.homepage_override.mstone", "ignore");', 'user_pref("termsofuse.bypassNotification", true);', 'user_pref("browser.preonboarding.enabled", false);') | Set-Content "$t\p-$n\user.js"
}
Start-Sleep 2
# As at home: the browser's own window with two tabs, the song in the second one and then in front.
foreach ($front in "song", "other") {
  "######## in front: $front"
  $pages = if ($front -eq "song") { "http://127.0.0.1:8000/zen.html" } else { "http://127.0.0.1:8000/other.html|http://127.0.0.1:8000/zen.html" }
  Add-Content "$t\p-zen\user.js" ('user_pref("browser.startup.page", 1); user_pref("browser.startup.homepage", "' + $pages + '");')
  Start-Process $zen -ArgumentList "-no-remote", "-profile", "$t\p-zen"
  Start-Sleep 20
  Get-Process zen | Where-Object MainWindowTitle | ForEach-Object MainWindowTitle
  cargo test --locked live_firefox -- --ignored --nocapture --test-threads 1
  cargo test --locked live_tree -- --ignored --nocapture --test-threads 1
  Get-Process zen | Stop-Process -Force; Start-Sleep 3
}
