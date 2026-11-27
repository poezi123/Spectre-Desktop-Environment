use std::collections::HashMap;
use std::time::Duration;

use spectre_status::bluetooth::Device;
use spectre_status::network::{wifi_icon, Wifi};
use spectre_status::{Bluetooth, Network};
use zbus::zvariant::{ObjectPath, OwnedObjectPath, Value};

use crate::menu::{Entry, Mark};

pub const SWITCH: i32 = 1;
pub const SETTINGS: i32 = 2;
pub const FIND: i32 = 3;
pub const FIRST_ROW: i32 = 100;
pub const FIRST_NEW: i32 = 300;
pub const NEW_DEVICES: i32 = 299;

pub const PASSWORD: i32 = 1;
pub const JOIN: i32 = 2;

const MOST_NETWORKS: usize = 12;
const NM: &str = "org.freedesktop.NetworkManager";
const WIFI_DEVICE: u32 = 2;
const ACTIVATED: u32 = 2;
const DEACTIVATED: u32 = 4;

fn row(id: i32, label: &str, icon: &str) -> Entry {
    let mut entry = Entry::new(id);
    entry.label = label.to_owned();
    entry.icon_name = icon.to_owned();
    entry
}

fn separator() -> Entry {
    let mut entry = Entry::new(0);
    entry.separator = true;
    entry
}

fn note(label: &str) -> Entry {
    let mut entry = row(0, label, "");
    entry.enabled = false;
    entry
}

pub fn network_entries(network: &Network, list: &[Wifi], settings: bool) -> Vec<Entry> {
    let mut entries = Vec::new();
    if network.link == spectre_status::network::Link::Wired {
        entries.push(note("Wired: connected"));
    }
    if network.has_wifi {
        let mut switch = row(SWITCH, "Wi-Fi", "");
        switch.mark = Mark::Check(network.wifi_on);
        entries.push(switch);
    }
    if network.has_wifi && network.wifi_on {
        entries.push(separator());
        if list.is_empty() {
            entries.push(note("Looking for networks…"));
        }
        for (index, wifi) in list.iter().take(MOST_NETWORKS).enumerate() {
            let mut label = wifi.name.clone();
            if wifi.key_management().is_none() {
                label.push_str(" (enterprise)");
            }
            let mut entry = row(FIRST_ROW + index as i32, &label, wifi_icon(wifi.signal));
            entry.mark = Mark::Radio(wifi.in_use);
            entry.enabled = wifi.key_management().is_some();
            entries.push(entry);
        }
    }
    if settings {
        entries.push(separator());
        entries.push(row(SETTINGS, "Network settings", "preferences-system-network"));
    }
    entries
}

pub fn bluetooth_entries(bluetooth: &Bluetooth, devices: &[Device], settings: bool) -> Vec<Entry> {
    let mut entries = Vec::new();
    let mut switch = row(SWITCH, "Bluetooth", "");
    switch.mark = Mark::Check(bluetooth.powered);
    entries.push(switch);

    if bluetooth.powered {
        let mut known = Vec::new();
        let mut new = Vec::new();
        for (index, device) in devices.iter().enumerate() {
            if device.paired {
                let mut entry = row(FIRST_ROW + index as i32, &device.name, "");
                entry.mark = Mark::Check(device.connected);
                known.push(entry);
            } else {
                new.push(row(FIRST_NEW + index as i32, &device.name, ""));
            }
        }
        entries.push(separator());
        if known.is_empty() {
            entries.push(note("No paired devices"));
        }
        entries.extend(known);
        entries.push(separator());
        entries.push(row(FIND, "Look for new devices", "edit-find"));
        if !new.is_empty() {
            let mut more = row(NEW_DEVICES, "Pair a new device", "list-add");
            more.children = new;
            entries.push(more);
        }
    }
    if settings {
        entries.push(separator());
        entries.push(row(SETTINGS, "Bluetooth settings", "preferences-system-bluetooth"));
    }
    entries
}

pub fn password_entries(name: &str, typed: &str) -> Vec<Entry> {
    let mut field = match typed.is_empty() {
        true => row(PASSWORD, "Type the password", "dialog-password"),
        false => row(PASSWORD, &"•".repeat(typed.chars().count().min(32)), "dialog-password"),
    };
    field.enabled = true;
    vec![
        note(&format!("Password for {name}")),
        field,
        separator(),
        row(JOIN, "Connect", "network-connect"),
    ]
}

pub fn is_address(text: &str) -> bool {
    let parts: Vec<&str> = text.split(':').collect();
    if parts.len() != 6 {
        return false;
    }
    for part in parts {
        if part.len() != 2 || !part.chars().all(|c| c.is_ascii_hexdigit()) {
            return false;
        }
    }
    true
}

pub fn join_with_password(name: String, key_management: &'static str, password: String) {
    std::thread::spawn(move || {
        if let Err(err) = join(&name, key_management, &password) {
            tracing::warn!(%err, %name, "could not join the network");
            tell(&format!("Could not connect to {name}"), "Check the password and try again.");
        }
    });
}

fn join(name: &str, key_management: &str, password: &str) -> zbus::Result<()> {
    let bus = zbus::blocking::Connection::system()?;
    let manager = zbus::blocking::Proxy::new(&bus, NM, "/org/freedesktop/NetworkManager", NM)?;
    let device = wifi_device(&bus, &manager)?;

    let mut connection: HashMap<&str, Value> = HashMap::new();
    connection.insert("id", Value::from(name));
    connection.insert("type", Value::from("802-11-wireless"));
    let mut wireless: HashMap<&str, Value> = HashMap::new();
    wireless.insert("ssid", Value::from(name.as_bytes().to_vec()));
    wireless.insert("mode", Value::from("infrastructure"));
    let mut security: HashMap<&str, Value> = HashMap::new();
    security.insert("key-mgmt", Value::from(key_management));
    security.insert("psk", Value::from(password));
    let mut settings: HashMap<&str, HashMap<&str, Value>> = HashMap::new();
    settings.insert("connection", connection);
    settings.insert("802-11-wireless", wireless);
    settings.insert("802-11-wireless-security", security);

    let anywhere = ObjectPath::try_from("/")?;
    let (saved, active): (OwnedObjectPath, OwnedObjectPath) =
        manager.call("AddAndActivateConnection", &(settings, device, anywhere))?;

    let watched = zbus::blocking::Proxy::new(&bus, NM, active.as_str(), "org.freedesktop.NetworkManager.Connection.Active")?;
    for _ in 0..60 {
        std::thread::sleep(Duration::from_millis(500));
        let state: u32 = match watched.get_property("State") {
            Ok(state) => state,
            Err(_) => DEACTIVATED,
        };
        if state == ACTIVATED {
            return Ok(());
        }
        if state == DEACTIVATED {
            break;
        }
    }

    let stored = zbus::blocking::Proxy::new(&bus, NM, saved.as_str(), "org.freedesktop.NetworkManager.Settings.Connection")?;
    let _: () = stored.call("Delete", &())?;
    Err(zbus::Error::Failure(String::from("the network did not accept the password")))
}

fn wifi_device(bus: &zbus::blocking::Connection, manager: &zbus::blocking::Proxy) -> zbus::Result<OwnedObjectPath> {
    let devices: Vec<OwnedObjectPath> = manager.call("GetDevices", &())?;
    for device in devices {
        let proxy = zbus::blocking::Proxy::new(bus, NM, device.as_str(), "org.freedesktop.NetworkManager.Device")?;
        let kind: u32 = proxy.get_property("DeviceType").unwrap_or(0);
        if kind == WIFI_DEVICE {
            return Ok(device);
        }
    }
    Err(zbus::Error::Failure(String::from("there is no Wi-Fi device")))
}

fn tell(summary: &str, body: &str) {
    let Ok(bus) = zbus::blocking::Connection::session() else {
        return;
    };
    let hints: HashMap<&str, Value> = HashMap::new();
    let actions: Vec<&str> = Vec::new();
    let message = ("Spectre", 0u32, "network-wireless", summary, body, actions, hints, -1i32);
    let sent = bus.call_method(
        Some("org.freedesktop.Notifications"),
        "/org/freedesktop/Notifications",
        Some("org.freedesktop.Notifications"),
        "Notify",
        &message,
    );
    if let Err(err) = sent {
        tracing::debug!(?err, "could not show a notification");
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use spectre_status::network::Link;

    fn wifi(name: &str, signal: u8, security: &str, in_use: bool) -> Wifi {
        Wifi { name: name.to_owned(), signal, security: security.to_owned(), in_use }
    }

    #[test]
    fn the_network_menu_lists_networks_with_the_used_one_marked() {
        let network = Network { link: Link::Wireless { name: String::from("Home"), signal: 70 }, has_wifi: true, wifi_on: true };
        let list = [wifi("Home", 70, "WPA2", true), wifi("Work", 40, "WPA2 802.1X", false)];
        let entries = network_entries(&network, &list, false);
        assert_eq!(entries[0].mark, Mark::Check(true));
        let home = entries.iter().find(|e| e.id == FIRST_ROW).unwrap();
        assert_eq!(home.mark, Mark::Radio(true));
        let work = entries.iter().find(|e| e.id == FIRST_ROW + 1).unwrap();
        assert!(!work.enabled);
    }

    #[test]
    fn with_wifi_off_only_the_switch_is_shown() {
        let network = Network { link: Link::Wired, has_wifi: true, wifi_on: false };
        let entries = network_entries(&network, &[wifi("Home", 70, "WPA2", false)], false);
        assert!(entries.iter().all(|e| e.id < FIRST_ROW));
    }

    #[test]
    fn new_bluetooth_devices_sit_in_their_own_submenu() {
        let bluetooth = Bluetooth { powered: true, connected: 1 };
        let devices = [
            Device { address: String::from("A"), name: String::from("Speaker"), paired: true, connected: true },
            Device { address: String::from("B"), name: String::from("Mouse"), paired: false, connected: false },
        ];
        let entries = bluetooth_entries(&bluetooth, &devices, false);
        let speaker = entries.iter().find(|e| e.label == "Speaker").unwrap();
        assert_eq!(speaker.mark, Mark::Check(true));
        let new = entries.iter().find(|e| e.id == NEW_DEVICES).unwrap();
        assert_eq!(new.children.len(), 1);
        assert_eq!(new.children[0].id, FIRST_NEW + 1);
    }

    #[test]
    fn the_password_is_shown_as_dots() {
        let entries = password_entries("Home", "geheim");
        assert_eq!(entries[1].label, "••••••");
        assert_eq!(password_entries("Home", "")[1].label, "Type the password");
    }

    #[test]
    fn only_real_addresses_reach_the_shell() {
        assert!(is_address("AA:BB:CC:00:11:22"));
        assert!(!is_address("AA:BB:CC:00:11:22; rm -rf ~"));
        assert!(!is_address("AA:BB"));
    }
}
