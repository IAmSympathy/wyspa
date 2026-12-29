//! Pressing a notification's button for its app, as Windows does: through
//! the activator the app registered, or the address the button names.

use std::path::PathBuf;

use windows::ApplicationModel::Package;
use windows::Management::Deployment::PackageManager;
use windows::Win32::System::Com::{CLSCTX_LOCAL_SERVER, CoAllowSetForegroundWindow, CoCreateInstance};
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
use windows::Win32::UI::Notifications::{INotificationActivationCallback, NOTIFICATION_USER_INPUT_DATA};
use windows::Win32::Foundation::PROPERTYKEY;
use windows::Win32::UI::Shell::{IShellItem2, SHCreateItemFromParsingName, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
use windows::core::{GUID, HSTRING, IUnknown, Interface, PCWSTR, w};

use super::toast::{Does, launchable};
use crate::log;

/// `System.AppUserModel.ToastActivatorCLSID`, set on an app's Start menu entry.
const ACTIVATOR_KEY: PROPERTYKEY = PROPERTYKEY { fmtid: GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3), pid: 26 };

/// Where the package of this family is installed.
pub fn package_folder(family: &str) -> Option<PathBuf> {
    let found = PackageManager::new().ok()?.FindPackagesByUserSecurityIdPackageFamilyName(&HSTRING::new(), &HSTRING::from(family)).ok()?;
    let package: Package = found.into_iter().next()?;
    Some(PathBuf::from(package.InstalledLocation().ok()?.Path().ok()?.to_string_lossy()))
}

/// The activator the app `aumid` registered, if it has one.
pub fn activator(aumid: &str) -> Option<GUID> {
    if !crate::taskbar::pins::valid_app_id(aumid) || aumid.contains("..") {
        return None;
    }
    registered(aumid).or_else(|| of_start_menu(aumid)).or_else(|| of_package(aumid))
}

fn registered(aumid: &str) -> Option<GUID> {
    let key = HSTRING::from(format!(r"Software\Classes\AppUserModelId\{aumid}"));
    [HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE].into_iter().find_map(|root| {
        let mut buf = [0u16; 64];
        let mut len = size_of_val(&buf) as u32;
        let r = unsafe { RegGetValueW(root, PCWSTR(key.as_ptr()), w!("CustomActivator"), RRF_RT_REG_SZ, None, Some(buf.as_mut_ptr().cast()), Some(&mut len)) };
        r.is_ok().then(|| guid(&String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)]))).flatten()
    })
}

fn of_start_menu(aumid: &str) -> Option<GUID> {
    let at = HSTRING::from(format!("shell:AppsFolder\\{aumid}"));
    let item: IShellItem2 = unsafe { SHCreateItemFromParsingName(&at, None) }.ok()?;
    unsafe { item.GetCLSID(&ACTIVATOR_KEY) }.ok().filter(|g| *g != GUID::zeroed())
}

/// A package names its activator in its manifest.
fn of_package(aumid: &str) -> Option<GUID> {
    let (family, _) = aumid.split_once('!')?;
    let manifest = std::fs::read_to_string(package_folder(family)?.join("AppxManifest.xml")).ok()?;
    in_manifest(&manifest)
}

fn in_manifest(manifest: &str) -> Option<GUID> {
    let (_, after) = manifest.split_once("ToastActivatorCLSID=")?;
    let quote = after.chars().next()?;
    guid(after[1..].split(quote).next()?)
}

/// `{xxxxxxxx-xxxx-xxxx-xxxx-xxxxxxxxxxxx}`, with or without the braces.
fn guid(s: &str) -> Option<GUID> {
    let hex: String = s.trim().trim_start_matches('{').trim_end_matches('}').split('-').collect();
    let sound = hex.len() == 32 && hex.chars().all(|c| c.is_ascii_hexdigit());
    sound.then(|| u128::from_str_radix(&hex, 16).ok()).flatten().map(GUID::from_u128)
}

/// Does for the app `aumid` what a button or a click on its notification asks.
pub fn perform(aumid: &str, does: &Does, chosen: Vec<(String, String)>) {
    match does {
        Does::Activate(args) => activate(aumid.to_string(), args.clone(), chosen),
        Does::Launch(uri) if launchable(uri) => launch(uri),
        Does::Open => {
            crate::taskbar::pins::launch_app(aumid);
        }
        Does::Launch(_) | Does::Dismiss => {}
    }
}

/// Tells the app `aumid` that a button was pressed, with what was chosen
/// (id, value). On a thread of its own: the app may have to start first.
fn activate(aumid: String, args: String, chosen: Vec<(String, String)>) {
    crate::net::spawn("notification button", move || {
        let Some(clsid) = activator(&aumid) else { return };
        let done = (|| -> windows::core::Result<()> {
            let app: INotificationActivationCallback = unsafe { CoCreateInstance(&clsid, None, CLSCTX_LOCAL_SERVER) }?;
            // It may bring its window up.
            if let Ok(unknown) = app.cast::<IUnknown>() {
                let _ = unsafe { CoAllowSetForegroundWindow(&unknown, None) };
            }
            let held: Vec<(HSTRING, HSTRING)> = chosen.iter().map(|(k, v)| (HSTRING::from(k), HSTRING::from(v))).collect();
            let data: Vec<NOTIFICATION_USER_INPUT_DATA> = held.iter().map(|(k, v)| NOTIFICATION_USER_INPUT_DATA { Key: PCWSTR(k.as_ptr()), Value: PCWSTR(v.as_ptr()) }).collect();
            unsafe { app.Activate(&HSTRING::from(&aumid), &HSTRING::from(&args), &data) }
        })();
        if let Err(e) = done {
            log::debug(&format!("telling an app of its notification failed, opening it: {e}"));
            crate::taskbar::pins::launch_app(&aumid);
        }
    });
}

/// Opens the address a button names (`toast::launchable`).
fn launch(uri: &str) {
    let uri = HSTRING::from(uri);
    unsafe { ShellExecuteW(None, w!("open"), &uri, None, None, SW_SHOWNORMAL) };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_activator_is_read_from_a_manifest() {
        let m = r#"<desktop:ToastNotificationActivation ToastActivatorCLSID="9f4c2855-9f79-4b39-a8d0-e1d42de1d5f3"/>"#;
        assert_eq!(in_manifest(m), Some(GUID::from_u128(0x9F4C2855_9F79_4B39_A8D0_E1D42DE1D5F3)));
        assert_eq!(guid("{9F4C2855-9F79-4B39-A8D0-E1D42DE1D5F3}"), in_manifest(m));
        assert_eq!(guid("nope"), None);
    }
}
