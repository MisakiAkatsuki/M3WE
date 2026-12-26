//! Windows system information for the active viewport. No project or account paths.
use serde_json::{Value, json};
use winreg::{RegKey, enums::HKEY_LOCAL_MACHINE};

fn key(path: &str) -> Option<RegKey> {
    RegKey::predef(HKEY_LOCAL_MACHINE).open_subkey(path).ok()
}

fn os_version() -> Option<String> {
    let os = key(r"SOFTWARE\Microsoft\Windows NT\CurrentVersion")?;
    let build = os
        .get_value::<String, _>("CurrentBuildNumber")
        .ok()?
        .parse::<u32>()
        .ok()?;
    let generation = if build >= 22000 { "11" } else { "10" };
    let mut label = format!("Windows {generation}");
    if let Ok(display) = os.get_value::<String, _>("DisplayVersion") {
        if display.chars().all(|c| c.is_ascii_alphanumeric()) {
            label.push(' ');
            label.push_str(&display);
        }
    }
    let revision = os
        .get_value::<u32, _>("UBR")
        .map(|n| format!(".{n}"))
        .unwrap_or_default();
    Some(format!("{label} ({build}{revision})"))
}

// DirectX may not expose a driver string. Do not guess between different
// versions for adapters sharing the same marketing name.
fn installed_driver(name: &str) -> Option<String> {
    let class =
        key(r"SYSTEM\CurrentControlSet\Control\Class\{4d36e968-e325-11ce-bfc1-08002be10318}")?;
    let mut versions = class
        .enum_keys()
        .flatten()
        .filter(|s| s.len() == 4 && s.bytes().all(|b| b.is_ascii_digit()))
        .filter_map(|id| class.open_subkey(id).ok())
        .filter(|device| {
            device
                .get_value::<String, _>("DriverDesc")
                .is_ok_and(|value| value.eq_ignore_ascii_case(name))
        })
        .filter_map(|device| device.get_value::<String, _>("DriverVersion").ok())
        .filter(|v| !v.is_empty() && v.bytes().all(|b| b.is_ascii_digit() || b == b'.'));
    let first = versions.next()?;
    versions.all(|v| v == first).then_some(first)
}

pub(super) fn report(mut data: Value) -> Value {
    let adapter = &mut data["adapter"];
    if let Some(name) = adapter["name"].as_str() {
        if adapter["driver"].as_str().unwrap_or_default().is_empty() {
            adapter["driver"] = json!(installed_driver(name));
        }
    }
    let (h264, aac) = crate::export::mp4_components();
    data["h264"] = json!(h264);
    data["aac"] = json!(aac);
    data["os"] = json!(os_version());
    data["webview"] = json!(tauri::webview_version().ok());
    data
}
