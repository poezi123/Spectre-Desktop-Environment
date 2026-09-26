use std::path::{Path, PathBuf};

const PORTALS: &str = include_str!("../../spectre-session/share/xdg-desktop-portal/spectre-portals.conf");
const WLR_PORTAL: &str = include_str!("../../spectre-session/share/xdg-desktop-portal-wlr/config");

const PORTALS_NAME: &str = "spectre-portals.conf";

const FIRST_WLR_PORTAL: &str = "[screencast]\nchooser_type=none\nmax_fps=30\n";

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

pub fn with_full_path(text: &str, spectrectl: &Path) -> String {
    let command = format!("chooser_cmd={} pick-screen", spectrectl.display());
    text.replace("chooser_cmd=spectrectl pick-screen", &command)
}

fn spectrectl() -> PathBuf {
    let beside = std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|folder| folder.join("spectrectl")));
    match beside {
        Some(path) if path.exists() => path,
        _ => PathBuf::from("spectrectl"),
    }
}

fn write_if_missing(path: &Path, text: &str) {
    let ours_from_before = std::fs::read_to_string(path).is_ok_and(|old| old == FIRST_WLR_PORTAL);
    if path.exists() && !ours_from_before {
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
            let wlr = with_full_path(WLR_PORTAL, &spectrectl());
            write_if_missing(&home.join("xdg-desktop-portal-wlr").join("config"), &wlr);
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

    #[test]
    fn the_chooser_is_named_with_its_full_path() {
        let text = with_full_path(WLR_PORTAL, Path::new("/home/leon/.local/bin/spectrectl"));
        assert!(text.contains("chooser_cmd=/home/leon/.local/bin/spectrectl pick-screen"));
        assert!(text.contains("chooser_type=simple"));
    }
}
