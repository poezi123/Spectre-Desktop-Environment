use crate::{just_run, run};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    Offline,
    Wired,
    Wireless { name: String, signal: u8 },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Network {
    pub link: Link,
    pub has_wifi: bool,
    pub wifi_on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Wifi {
    pub name: String,
    pub signal: u8,
    pub security: String,
    pub in_use: bool,
}

impl Wifi {
    pub fn secured(&self) -> bool {
        !self.security.is_empty() && self.security != "--"
    }

    pub fn key_management(&self) -> Option<&'static str> {
        if self.security.contains("802.1X") {
            return None;
        }
        if self.security.contains("WPA3") && !self.security.contains("WPA2") {
            return Some("sae");
        }
        Some("wpa-psk")
    }
}

fn nmcli(args: &[&str]) -> Option<String> {
    let mut all = vec!["LC_ALL=C", "nmcli", "-t"];
    all.extend_from_slice(args);
    run("env", &all)
}

impl Network {
    pub fn read() -> Option<Self> {
        let devices = nmcli(&["-f", "TYPE,STATE,CONNECTION", "device"])?;
        let radio = nmcli(&["radio", "wifi"]).unwrap_or_default();
        let mut network = from_devices(&devices);
        network.wifi_on = radio.trim() == "enabled";
        if let Link::Wireless { name, .. } = &network.link {
            let name = name.clone();
            for wifi in Self::wifi_list() {
                if wifi.in_use || wifi.name == name {
                    network.link = Link::Wireless { name, signal: wifi.signal };
                    break;
                }
            }
        }
        Some(network)
    }

    pub fn wifi_list() -> Vec<Wifi> {
        let text = nmcli(&["-f", "IN-USE,SIGNAL,SECURITY,SSID", "device", "wifi", "list", "--rescan", "no"]);
        from_wifi_list(&text.unwrap_or_default())
    }

    pub fn rescan() {
        let _ = nmcli(&["device", "wifi", "rescan"]);
    }

    pub fn known_names() -> Vec<String> {
        let text = nmcli(&["-f", "NAME,TYPE", "connection", "show"]).unwrap_or_default();
        known_wifi_names(&text)
    }

    pub fn set_wifi(on: bool) -> bool {
        let word = match on {
            true => "on",
            false => "off",
        };
        just_run("nmcli", &["radio", "wifi", word])
    }

    pub fn icon_name(&self) -> &'static str {
        match &self.link {
            Link::Offline => "network-offline",
            Link::Wired => "network-wired",
            Link::Wireless { signal, .. } => wifi_icon(*signal),
        }
    }
}

pub fn wifi_icon(signal: u8) -> &'static str {
    match signal {
        0..=19 => "network-wireless-signal-none",
        20..=39 => "network-wireless-signal-weak",
        40..=59 => "network-wireless-signal-ok",
        60..=79 => "network-wireless-signal-good",
        _ => "network-wireless-signal-excellent",
    }
}

pub fn fields(line: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut letters = line.chars();
    while let Some(letter) = letters.next() {
        match letter {
            '\\' => {
                if let Some(next) = letters.next() {
                    current.push(next);
                }
            }
            ':' => out.push(std::mem::take(&mut current)),
            _ => current.push(letter),
        }
    }
    out.push(current);
    out
}

pub fn from_devices(text: &str) -> Network {
    let mut network = Network { link: Link::Offline, has_wifi: false, wifi_on: false };
    for line in text.lines() {
        let parts = fields(line);
        if parts.len() < 3 {
            continue;
        }
        let (kind, state, connection) = (parts[0].as_str(), parts[1].as_str(), parts[2].as_str());
        let connected = state == "connected";
        if kind == "wifi" {
            network.has_wifi = true;
            if connected {
                network.link = Link::Wireless { name: connection.to_owned(), signal: 0 };
            }
        }
        if kind == "ethernet" && connected && network.link == Link::Offline {
            network.link = Link::Wired;
        }
    }
    network
}

pub fn from_wifi_list(text: &str) -> Vec<Wifi> {
    let mut list: Vec<Wifi> = Vec::new();
    for line in text.lines() {
        let parts = fields(line);
        if parts.len() < 4 {
            continue;
        }
        let name = parts[3].clone();
        if name.is_empty() {
            continue;
        }
        let wifi = Wifi {
            in_use: parts[0] == "*",
            signal: parts[1].parse::<u8>().unwrap_or(0).min(100),
            security: parts[2].clone(),
            name,
        };
        let mut seen = false;
        for other in list.iter_mut() {
            if other.name == wifi.name {
                seen = true;
                if wifi.signal > other.signal || wifi.in_use {
                    *other = wifi.clone();
                }
            }
        }
        if !seen {
            list.push(wifi);
        }
    }
    list.sort_by(|a, b| b.in_use.cmp(&a.in_use).then(b.signal.cmp(&a.signal)));
    list
}

pub fn known_wifi_names(text: &str) -> Vec<String> {
    let mut names = Vec::new();
    for line in text.lines() {
        let parts = fields(line);
        if parts.len() >= 2 && parts[1] == "802-11-wireless" {
            names.push(parts[0].clone());
        }
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colons_inside_a_name_are_kept() {
        assert_eq!(fields(r"*:80:WPA2:Cafe\:Gast"), vec!["*", "80", "WPA2", "Cafe:Gast"]);
    }

    #[test]
    fn a_cable_counts_when_no_wifi_is_connected() {
        let text = "ethernet:connected:Wired 1\nloopback:connected (externally):lo\n";
        let network = from_devices(text);
        assert_eq!(network.link, Link::Wired);
        assert!(!network.has_wifi);
    }

    #[test]
    fn wifi_wins_over_a_cable() {
        let text = "wifi:connected:Home\nethernet:connected:Wired 1\n";
        let network = from_devices(text);
        assert_eq!(network.link, Link::Wireless { name: String::from("Home"), signal: 0 });
        assert!(network.has_wifi);
    }

    #[test]
    fn nothing_connected_is_offline() {
        let network = from_devices("wifi:disconnected:\nethernet:unavailable:\n");
        assert_eq!(network.link, Link::Offline);
        assert!(network.has_wifi);
    }

    #[test]
    fn the_wifi_list_keeps_each_name_once_with_the_best_signal() {
        let text = " :40:WPA2:Home\n*:70:WPA2:Home\n :90::Open Cafe\n :50:WPA1 WPA2:\n";
        let list = from_wifi_list(text);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Home");
        assert!(list[0].in_use);
        assert_eq!(list[0].signal, 70);
        assert_eq!(list[1].name, "Open Cafe");
        assert!(!list[1].secured());
        assert!(list[0].secured());
    }

    #[test]
    fn the_kind_of_password_follows_the_security() {
        let mut wifi = Wifi { name: String::from("x"), signal: 50, security: String::from("WPA2"), in_use: false };
        assert_eq!(wifi.key_management(), Some("wpa-psk"));
        wifi.security = String::from("WPA3");
        assert_eq!(wifi.key_management(), Some("sae"));
        wifi.security = String::from("WPA2 WPA3");
        assert_eq!(wifi.key_management(), Some("wpa-psk"));
        wifi.security = String::from("WPA2 802.1X");
        assert_eq!(wifi.key_management(), None);
    }

    #[test]
    fn only_wifi_connections_count_as_known_networks() {
        let text = "Home:802-11-wireless\nWired 1:802-3-ethernet\n";
        assert_eq!(known_wifi_names(text), vec![String::from("Home")]);
    }

    #[test]
    fn the_icon_follows_the_signal() {
        assert_eq!(wifi_icon(10), "network-wireless-signal-none");
        assert_eq!(wifi_icon(85), "network-wireless-signal-excellent");
    }
}
