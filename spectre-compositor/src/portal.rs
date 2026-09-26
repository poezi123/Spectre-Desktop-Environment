use std::path::{Path, PathBuf};

const PORTALS: &str = include_str!("../../spectre-session/share/xdg-desktop-portal/spectre-portals.conf");
const WLR_PORTAL: &str = include_str!("../../spectre-session/share/xdg-desktop-portal-wlr/config");

const PORTALS_NAME: &str = "spectre-portals.conf";

const SHARE_THE_SESSION: &str = "dbus-update-activation-environment --systemd \
    WAYLAND_DISPLAY XDG_CURRENT_DESKTOP XDG_SESSION_TYPE; \
    systemctl --user try-restart xdg-desktop-portal.service xdg-desktop-portal-wlr.service";

pub fn portal_folders(config_home: &Path, config_dirs: &str) -> Vec<PathBuf> {
    let mut folders = vec![config_home.join("xdg-desktop-portal")];
    for dir in config_dirs.split(':') {
        if !dir.is_empty() {
            folders.push(Path::new(dir).join("xdg-desktop-portal"));
        }
    }
    folders.push(PathBuf::from("/etc/xdg-desktop-portal"));
    folders.push(PathBuf::from("/usr/local/share/xdg-desktop-portal"));
    folders.push(PathBuf::from("/usr/share/xdg-desktop-portal"));
    folders
}

fn config_home() -> Option<PathBuf> {
    if let Some(path) = std::env::var_os("XDG_CONFIG_HOME") {
        return Some(PathBuf::from(path));
    }
    let home = std::env::var_os("HOME")?;
    Some(PathBuf::from(home).join(".config"))
}

fn write_if_missing(path: &Path, text: &str) {
    if path.exists() {
        return;
    }
    if let Some(parent) = path.parent() {
        if let Err(err) = std::fs::create_dir_all(parent) {
            tracing::warn!(?err, path = %parent.display(), "could not make a folder for the portal");
            return;
        }
    }
    match std::fs::write(path, text) {
        Ok(()) => tracing::info!(path = %path.display(), "set up the screen sharing portal"),
        Err(err) => tracing::warn!(?err, path = %path.display(), "could not write the portal setup"),
    }
}

impl crate::state::Spectre {
    pub fn prepare_the_portal(&mut self) {
        if let Some(home) = config_home() {
            let dirs = std::env::var("XDG_CONFIG_DIRS").unwrap_or_default();
            let known = portal_folders(&home, &dirs)
                .iter()
                .any(|folder| folder.join(PORTALS_NAME).exists());
            if !known {
                write_if_missing(&home.join("xdg-desktop-portal").join(PORTALS_NAME), PORTALS);
            }
            write_if_missing(&home.join("xdg-desktop-portal-wlr").join("config"), WLR_PORTAL);
        }
        let command = format!("sh -c '{SHARE_THE_SESSION}'");
        self.spawn_pid(&command);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_user_folder_is_looked_at_first_and_the_system_last() {
        let folders = portal_folders(Path::new("/home/leon/.config"), "/etc/xdg:/opt/xdg");
        assert_eq!(folders[0], PathBuf::from("/home/leon/.config/xdg-desktop-portal"));
        assert_eq!(folders[1], PathBuf::from("/etc/xdg/xdg-desktop-portal"));
        assert_eq!(folders[2], PathBuf::from("/opt/xdg/xdg-desktop-portal"));
        assert_eq!(folders.last(), Some(&PathBuf::from("/usr/share/xdg-desktop-portal")));
    }

    #[test]
    fn screen_sharing_goes_to_the_wlr_portal() {
        assert!(PORTALS.contains("org.freedesktop.impl.portal.ScreenCast=wlr"));
        assert!(WLR_PORTAL.contains("[screencast]"));
    }
}
