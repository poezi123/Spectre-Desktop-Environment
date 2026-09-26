use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "kebab-case")]
pub struct Display {
    pub resolution: String,
    pub scale: f64,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub screens: Vec<Screen>,
}

impl Default for Display {
    fn default() -> Self {
        Self { resolution: String::from("auto"), scale: 1.0, screens: Vec::new() }
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(default, rename_all = "kebab-case")]
pub struct Screen {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub place: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WantedMode {
    pub width: i32,
    pub height: i32,
    pub refresh: Option<u32>,
}

impl Display {
    pub fn wanted_mode(&self) -> Option<WantedMode> {
        parse_mode(&self.resolution)
    }

    pub fn output_scale(&self) -> f64 {
        drivable_scale(self.scale)
    }

    pub fn screen(&self, name: &str) -> Option<&Screen> {
        self.screens.iter().find(|screen| screen.name == name)
    }

    pub fn screen_mut(&mut self, name: &str) -> &mut Screen {
        let found = self.screens.iter().position(|screen| screen.name == name);
        let index = match found {
            Some(index) => index,
            None => {
                self.screens.push(Screen { name: name.to_owned(), ..Screen::default() });
                self.screens.len() - 1
            }
        };
        &mut self.screens[index]
    }

    pub fn resolution_for(&self, name: &str) -> String {
        let own = self.screen(name).and_then(|screen| screen.resolution.clone());
        own.unwrap_or_else(|| self.resolution.clone())
    }

    pub fn mode_for(&self, name: &str) -> Option<WantedMode> {
        parse_mode(&self.resolution_for(name))
    }

    pub fn scale_for(&self, name: &str) -> f64 {
        match self.screen(name).and_then(|screen| screen.scale) {
            Some(scale) => drivable_scale(scale),
            None => self.output_scale(),
        }
    }

    pub fn is_on(&self, name: &str) -> bool {
        self.screen(name).and_then(|screen| screen.on).unwrap_or(true)
    }

    pub fn screens_to_drive(&self, names: &[String]) -> Vec<String> {
        let mut wanted = Vec::new();
        for name in names {
            if self.is_on(name) {
                wanted.push(name.clone());
            }
        }
        if wanted.is_empty() {
            return names.to_vec();
        }
        wanted
    }

    pub fn place_of(&self, name: &str) -> Option<u32> {
        self.screen(name).and_then(|screen| screen.place)
    }

    pub fn left_to_right(&self, names: &[String]) -> Vec<String> {
        let mut ordered = names.to_vec();
        ordered.sort_by(|a, b| {
            let a_place = self.place_of(a).unwrap_or(u32::MAX);
            let b_place = self.place_of(b).unwrap_or(u32::MAX);
            a_place.cmp(&b_place).then_with(|| a.cmp(b))
        });
        ordered
    }

    pub fn move_screen(&mut self, names: &[String], name: &str, place: usize) {
        let mut ordered = self.left_to_right(names);
        let Some(from) = ordered.iter().position(|other| other == name) else {
            return;
        };
        let moved = ordered.remove(from);
        let place = place.min(ordered.len());
        ordered.insert(place, moved);
        for (index, other) in ordered.iter().enumerate() {
            self.screen_mut(other).place = Some(index as u32 + 1);
        }
    }
}

fn drivable_scale(scale: f64) -> f64 {
    if scale.is_finite() {
        scale.clamp(0.5, 4.0)
    } else {
        1.0
    }
}

fn parse_mode(text: &str) -> Option<WantedMode> {
    let text = text.trim();
    if text.is_empty() || text.eq_ignore_ascii_case("auto") {
        return None;
    }
    let (size, refresh) = match text.split_once('@') {
        Some((size, hz)) => (size, hz.trim().parse::<u32>().ok()),
        None => (text, None),
    };
    let (w, h) = size.split_once(['x', 'X'])?;
    let width = w.trim().parse::<i32>().ok()?;
    let height = h.trim().parse::<i32>().ok()?;
    if width <= 0 || height <= 0 {
        return None;
    }
    Some(WantedMode { width, height, refresh })
}

pub fn format_mode(width: i32, height: i32, refresh: Option<u32>) -> String {
    match refresh {
        Some(hz) => format!("{width}x{height}@{hz}"),
        None => format!("{width}x{height}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn auto_is_the_default_and_means_the_preferred_mode() {
        let display = Display::default();
        assert_eq!(display.resolution, "auto");
        assert!(display.wanted_mode().is_none());
    }

    #[test]
    fn a_plain_resolution_parses() {
        let m = parse_mode("1920x1080").unwrap();
        assert_eq!((m.width, m.height, m.refresh), (1920, 1080, None));
    }

    #[test]
    fn a_refresh_rate_may_be_pinned() {
        let m = parse_mode("2560x1440@144").unwrap();
        assert_eq!((m.width, m.height, m.refresh), (2560, 1440, Some(144)));
    }

    #[test]
    fn whitespace_and_capitals_are_tolerated() {
        assert_eq!(parse_mode(" 1280X800 "), parse_mode("1280x800"));
        assert!(parse_mode("AUTO").is_none());
    }

    #[test]
    fn nonsense_falls_back_to_auto_rather_than_failing_to_start() {
        for text in ["", "big", "1920", "1920x", "x1080", "0x0", "-1920x1080"] {
            assert!(parse_mode(text).is_none(), "{text}");
        }
    }

    #[test]
    fn the_scale_is_clamped_to_something_drivable() {
        assert_eq!(Display { scale: 0.0, ..Default::default() }.output_scale(), 0.5);
        assert_eq!(Display { scale: 99.0, ..Default::default() }.output_scale(), 4.0);
        assert_eq!(Display { scale: f64::NAN, ..Default::default() }.output_scale(), 1.0);
        assert_eq!(Display { scale: 1.5, ..Default::default() }.output_scale(), 1.5);
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(|name| name.to_string()).collect()
    }

    #[test]
    fn a_screen_of_its_own_wins_over_the_default() {
        let mut display = Display { resolution: String::from("1920x1080"), ..Default::default() };
        display.screen_mut("HDMI-A-1").resolution = Some(String::from("1280x720@60"));
        display.screen_mut("HDMI-A-1").scale = Some(1.5);
        let own = display.mode_for("HDMI-A-1").unwrap();
        assert_eq!((own.width, own.height), (1280, 720));
        assert_eq!(display.scale_for("HDMI-A-1"), 1.5);
        let other = display.mode_for("DP-1").unwrap();
        assert_eq!((other.width, other.height), (1920, 1080));
        assert_eq!(display.scale_for("DP-1"), 1.0);
    }

    #[test]
    fn screens_line_up_by_place_and_then_by_name() {
        let mut display = Display::default();
        let all = names(&["DP-1", "DP-2", "HDMI-A-1"]);
        assert_eq!(display.left_to_right(&all), all);
        display.screen_mut("HDMI-A-1").place = Some(1);
        assert_eq!(display.left_to_right(&all), names(&["HDMI-A-1", "DP-1", "DP-2"]));
    }

    #[test]
    fn moving_a_screen_numbers_every_screen_again() {
        let mut display = Display::default();
        let all = names(&["DP-1", "DP-2", "HDMI-A-1"]);
        display.move_screen(&all, "HDMI-A-1", 0);
        assert_eq!(display.left_to_right(&all), names(&["HDMI-A-1", "DP-1", "DP-2"]));
        display.move_screen(&all, "HDMI-A-1", 9);
        assert_eq!(display.left_to_right(&all), names(&["DP-1", "DP-2", "HDMI-A-1"]));
        assert_eq!(display.place_of("HDMI-A-1"), Some(3));
    }

    #[test]
    fn a_screen_that_is_off_is_not_driven_unless_every_screen_is_off() {
        let mut display = Display::default();
        let all = names(&["DP-1", "HDMI-A-1"]);
        assert_eq!(display.screens_to_drive(&all), all);
        display.screen_mut("HDMI-A-1").on = Some(false);
        assert!(!display.is_on("HDMI-A-1"));
        assert_eq!(display.screens_to_drive(&all), names(&["DP-1"]));
        display.screen_mut("DP-1").on = Some(false);
        assert_eq!(display.screens_to_drive(&all), all, "never a black session");
    }

    #[test]
    fn screens_survive_a_trip_through_the_file() {
        let mut display = Display::default();
        display.screen_mut("DP-1").scale = Some(1.25);
        let text = toml::to_string(&display).unwrap();
        let back: Display = toml::from_str(&text).unwrap();
        assert_eq!(back, display);
        let plain: Display = toml::from_str("resolution = \"auto\"").unwrap();
        assert!(plain.screens.is_empty());
    }

    #[test]
    fn formatting_round_trips_through_parsing() {
        for (w, h, hz) in [(1920, 1080, None), (1280, 720, Some(60))] {
            let text = format_mode(w, h, hz);
            let parsed = parse_mode(&text).unwrap();
            assert_eq!((parsed.width, parsed.height, parsed.refresh), (w, h, hz));
        }
    }
}
