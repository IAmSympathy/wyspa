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
Start-Process $zen -ArgumentList "-no-remote", "-profile", "$t\p-zen", "http://127.0.0.1:8000/zen.html"
Start-Process $fox -ArgumentList "-no-remote", "-profile", "$t\p-fox", "http://127.0.0.1:8000/fox.html"
Start-Sleep 25
Get-Process zen, firefox -ErrorAction SilentlyContinue | Where-Object MainWindowTitle | Select-Object Name, MainWindowTitle | Format-List
cargo test --locked live_firefox -- --ignored --nocapture --test-threads 1
# The song goes on in the background, behind another tab.
Start-Process $zen -ArgumentList "-profile", "$t\p-zen", "-new-tab", "about:blank"
Start-Sleep 8
"== behind another tab"
cargo test --locked live_firefox -- --ignored --nocapture --test-threads 1
