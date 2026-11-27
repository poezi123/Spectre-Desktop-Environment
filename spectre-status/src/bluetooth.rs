use crate::run;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bluetooth {
    pub powered: bool,
    pub connected: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Device {
    pub address: String,
    pub name: String,
    pub paired: bool,
    pub connected: bool,
}

fn bluetoothctl(args: &[&str]) -> Option<String> {
    let mut all = vec!["2", "bluetoothctl"];
    all.extend_from_slice(args);
    run("timeout", &all)
}

impl Bluetooth {
    pub fn read() -> Option<Self> {
        let shown = bluetoothctl(&["show"])?;
        let powered = is_powered(&shown)?;
        let mut connected = 0;
        if powered {
            let text = bluetoothctl(&["devices", "Connected"]).unwrap_or_default();
            connected = addresses(&text).len();
        }
        Some(Self { powered, connected })
    }

    pub fn devices() -> Vec<Device> {
        let all = bluetoothctl(&["devices"]).unwrap_or_default();
        let paired = bluetoothctl(&["devices", "Paired"]).unwrap_or_default();
        let connected = bluetoothctl(&["devices", "Connected"]).unwrap_or_default();
        combine(&all, &paired, &connected)
    }
}

pub fn is_powered(shown: &str) -> Option<bool> {
    for line in shown.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Powered:") {
            return Some(value.trim() == "yes");
        }
    }
    None
}

pub fn named(text: &str) -> Vec<(String, String)> {
    let mut devices = Vec::new();
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("Device ") else {
            continue;
        };
        let (address, name) = rest.split_once(' ').unwrap_or((rest, ""));
        let mut name = name.trim().to_owned();
        if name.is_empty() {
            name = address.to_owned();
        }
        devices.push((address.to_owned(), name));
    }
    devices
}

fn addresses(text: &str) -> Vec<String> {
    let mut found = Vec::new();
    for (address, _) in named(text) {
        found.push(address);
    }
    found
}

pub fn combine(all: &str, paired: &str, connected: &str) -> Vec<Device> {
    let paired = addresses(paired);
    let connected = addresses(connected);
    let mut devices = Vec::new();
    for (address, name) in named(all) {
        let looks_like_address = name.replace('-', ":") == address;
        let is_paired = paired.contains(&address);
        if looks_like_address && !is_paired {
            continue;
        }
        devices.push(Device {
            paired: is_paired,
            connected: connected.contains(&address),
            address,
            name,
        });
    }
    devices.sort_by(|a, b| b.connected.cmp(&a.connected).then(b.paired.cmp(&a.paired)).then(a.name.cmp(&b.name)));
    devices
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_power_line_says_whether_bluetooth_is_on() {
        let shown = "Controller 00:11:22:33:44:55 (public)\n\tName: pc\n\tPowered: yes\n";
        assert_eq!(is_powered(shown), Some(true));
        assert_eq!(is_powered("\tPowered: no\n"), Some(false));
        assert_eq!(is_powered("No default controller available\n"), None);
    }

    #[test]
    fn a_device_line_gives_its_address_and_name() {
        let text = "Device AA:BB:CC:DD:EE:FF LG SJ3(13)\nsomething else\n";
        let devices = named(text);
        assert_eq!(devices, vec![(String::from("AA:BB:CC:DD:EE:FF"), String::from("LG SJ3(13)"))]);
    }

    #[test]
    fn devices_know_if_they_are_paired_and_connected() {
        let all = "Device AA:AA:AA:AA:AA:AA Speaker\nDevice BB:BB:BB:BB:BB:BB Mouse\nDevice CC:CC:CC:CC:CC:CC CC-CC-CC-CC-CC-CC\n";
        let paired = "Device AA:AA:AA:AA:AA:AA Speaker\n";
        let connected = "Device AA:AA:AA:AA:AA:AA Speaker\n";
        let devices = combine(all, paired, connected);
        assert_eq!(devices.len(), 2);
        assert_eq!(devices[0].name, "Speaker");
        assert!(devices[0].paired && devices[0].connected);
        assert_eq!(devices[1].name, "Mouse");
        assert!(!devices[1].paired);
    }
}
