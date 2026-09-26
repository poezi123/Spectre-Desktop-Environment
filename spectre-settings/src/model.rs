use std::path::PathBuf;

use spectre_config::effects::PATTERN_RATES;
use spectre_config::terminal::{MAX_FONT_SIZE, MIN_FONT_SIZE};
use spectre_config::{Config, PanelPosition, Profile, WallpaperMode, WorkspaceTransition};
use spectre_theme::PatternKind;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Field {
    ScreenChoice,
    Resolution,
    OutputScale,
    ScreenPlace,
    ScreenOn,
    Profile,
    Wallpaper,
    WallpaperMode,
    CornerRadius,
    TitlebarHeight,
    BorderWidth,

    PatternKind,
    PatternAnimated,
    PatternSpeed,
    ColorCycle,
    ColorSpeed,
    PatternIntensity,

    Transition,
    Blur,
    Shadows,
    RoundedCorners,
    WindowAnimations,
    AnimationSpeed,
    PatternRate,

    PanelEnabled,
    PanelPosition,
    PanelFloating,
    PanelOpacity,

    BlankAfter,
    LockAfter,

    KeyboardLayout,
    RepeatDelay,
    RepeatRate,
    PointerSpeed,
    NaturalScroll,
    TapToClick,
    LeftHanded,
    FocusFollowsMouse,

    TerminalFontSize,
    TerminalScrollback,

    Reset,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Control {
    Toggle(bool),
    Choice { index: usize, options: Vec<String> },
    Slider { value: f32, label: String },
    Button { label: String },
}

#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub field: Field,
    pub label: &'static str,
    pub help: &'static str,
    pub control: Control,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Section {
    pub title: &'static str,
    pub rows: Vec<Row>,
}

pub struct Settings {
    pub config: Config,
    pub wallpapers: Vec<Option<PathBuf>>,
    pub resolutions: Vec<String>,
    pub screens: Vec<spectre_ipc::Output>,
    pub chosen: usize,
}

impl Settings {
    pub fn new(config: Config) -> Self {
        let mut wallpapers: Vec<Option<PathBuf>> = vec![None];
        wallpapers.extend(spectre_config::desktop::find_wallpapers().into_iter().map(Some));
        if let Some(current) = config.desktop.wallpaper.clone() {
            if !wallpapers.iter().any(|w| w.as_ref() == Some(&current)) {
                wallpapers.push(Some(current));
            }
        }
        Self {
            config,
            wallpapers,
            resolutions: vec![AUTO.to_owned()],
            screens: Vec::new(),
            chosen: 0,
        }
    }

    pub fn slider_range(&self, field: Field) -> Option<(f32, f32)> {
        match field {
            Field::OutputScale => Some((MIN_SCALE as f32, MAX_SCALE as f32)),

            Field::CornerRadius => Some((0.0, MAX_RADIUS as f32)),
            Field::TitlebarHeight => Some((0.0, MAX_TITLEBAR as f32)),
            Field::BorderWidth => Some((0.0, MAX_BORDER as f32)),

            Field::PatternSpeed => Some((0.0, 1.0)),
            Field::ColorSpeed => Some((0.0, 1.0)),
            Field::PatternIntensity => Some((0.0, 1.0)),

            Field::AnimationSpeed => Some((0.0, MAX_SPEED)),

            Field::PanelOpacity => Some((0.0, 1.0)),

            Field::TerminalFontSize => Some((MIN_FONT_SIZE, MAX_FONT_SIZE)),

            Field::RepeatDelay => Some((MIN_REPEAT_DELAY as f32, MAX_REPEAT_DELAY as f32)),
            Field::RepeatRate => Some((MIN_REPEAT_RATE as f32, MAX_REPEAT_RATE as f32)),
            Field::PointerSpeed => Some((-1.0, 1.0)),

            _ => None,
        }
    }
    pub fn set_slider(&mut self, field: Field, value: f32) -> bool {
        let Some((min, max)) = self.slider_range(field) else {
            return false;
        };
        let before = self.config.clone();
        let t = if value.is_finite() { value.clamp(0.0, 1.0) } else { 0.0 };
        let scaled = min + t * (max - min);
        let pixels = |v: f32| v.round().clamp(0.0, u32::MAX as f32) as u32;

        match field {
            Field::OutputScale => self.set_scale(((scaled as f64) * 100.0).round() / 100.0),
            Field::CornerRadius => self.config.theme.metrics.corner_radius = pixels(scaled),
            Field::TitlebarHeight => self.config.theme.metrics.titlebar_height = pixels(scaled),
            Field::BorderWidth => self.config.theme.metrics.border_width = pixels(scaled),

            Field::PatternSpeed => self.set_patterns(|p| p.speed = scaled),
            Field::ColorSpeed => self.set_patterns(|p| p.color_speed = scaled),
            Field::PatternIntensity => self.set_patterns(|p| p.intensity = scaled),

            Field::AnimationSpeed => {
                self.custom();
                self.config.effects.animation_speed = scaled.max(0.1);
            }
            Field::PanelOpacity => self.config.panel.opacity = scaled.max(0.1),

            Field::TerminalFontSize => self.config.terminal.font_size = scaled.round(),

            Field::RepeatDelay => self.config.input.keyboard.repeat_delay = pixels(scaled / 10.0) * 10,
            Field::RepeatRate => self.config.input.keyboard.repeat_rate = pixels(scaled),
            Field::PointerSpeed => {
                self.config.input.pointer.accel_speed = (scaled as f64 * 20.0).round() / 20.0
            }

            _ => return false,
        }
        before != self.config
    }

    pub fn set_screens(&mut self, screens: &[spectre_ipc::Output]) {
        self.screens = screens.to_vec();
        if self.chosen >= self.screens.len() {
            self.chosen = 0;
        }
        let modes = match self.screens.get(self.chosen) {
            Some(screen) => screen.modes.clone(),
            None => Vec::new(),
        };
        self.set_modes(&modes);
    }

    fn chosen_name(&self) -> Option<String> {
        if self.screens.len() < 2 {
            return None;
        }
        self.screens.get(self.chosen).map(|screen| screen.name.clone())
    }

    fn screen_names(&self) -> Vec<String> {
        self.screens.iter().map(|screen| screen.name.clone()).collect()
    }

    fn current_resolution(&self) -> String {
        match self.chosen_name() {
            Some(name) => self.config.display.resolution_for(&name),
            None => self.config.display.resolution.clone(),
        }
    }

    fn set_resolution(&mut self, resolution: String) {
        match self.chosen_name() {
            Some(name) => self.config.display.screen_mut(&name).resolution = Some(resolution),
            None => self.config.display.resolution = resolution,
        }
    }

    fn current_scale(&self) -> f64 {
        match self.chosen_name() {
            Some(name) => self.config.display.scale_for(&name),
            None => self.config.display.output_scale(),
        }
    }

    fn set_scale(&mut self, scale: f64) {
        match self.chosen_name() {
            Some(name) => self.config.display.screen_mut(&name).scale = Some(scale),
            None => self.config.display.scale = scale,
        }
    }

    fn place_index(&self) -> usize {
        let Some(name) = self.chosen_name() else {
            return 0;
        };
        let ordered = self.config.display.left_to_right(&self.screen_names());
        ordered.iter().position(|other| *other == name).unwrap_or(0)
    }

    pub fn set_modes(&mut self, modes: &[spectre_ipc::Mode]) {
        let mut list = vec![AUTO.to_owned()];
        list.extend(modes.iter().map(|m| m.label()));
        let current = self.current_resolution();
        if !current.eq_ignore_ascii_case(AUTO) && !list.contains(&current) {
            list.push(current);
        }
        self.resolutions = list;
    }

    pub fn sections(&self) -> Vec<Section> {
        vec![
            Section { title: "Display", rows: self.display_rows() },
            Section {
                title: "Appearance",
                rows: vec![
                    self.row(Field::Profile, "Profile", "Preset over every effect"),
                    self.row(Field::Wallpaper, "Wallpaper", "Image behind the desktop"),
                    self.row(Field::WallpaperMode, "Wallpaper fit", "How it covers the screen"),
                    self.row(Field::CornerRadius, "Corner radius", "Roundness of windows"),
                    self.row(Field::TitlebarHeight, "Title bar height", "Server-side decorations"),
                    self.row(Field::BorderWidth, "Border width", "Hairline around a window"),
                ],
            },
            Section {
                title: "Spectre Pattern",
                rows: vec![
                    self.row(Field::PatternKind, "Pattern", "Contour texture"),
                    self.row(Field::PatternAnimated, "Move the lines", "Scroll the contour field"),
                    self.row(Field::PatternSpeed, "Line speed", "How fast the field scrolls"),
                    self.row(Field::ColorCycle, "Animate the RGB", "Colours travel, lines stay put"),
                    self.row(Field::ColorSpeed, "RGB speed", "How fast the colours travel"),
                    self.row(Field::PatternIntensity, "Intensity", "How strong the lines read"),
                ],
            },
            Section {
                title: "Effects",
                rows: vec![
                    self.row(Field::Transition, "Workspace switch", "Animation between desktops"),
                    self.row(Field::WindowAnimations, "Window animations", "Open, close and move"),
                    self.row(Field::AnimationSpeed, "Animation speed", "Higher is faster"),
                    self.row(Field::RoundedCorners, "Rounded corners", "Clip windows to a radius"),
                    self.row(Field::Shadows, "Shadows", "Drop shadow under windows"),
                    self.row(Field::Blur, "Blur", "Costs a full offscreen pass"),
                    self.row(Field::PatternRate, "Pattern frame rate", "Fewer frames use less power"),
                ],
            },
            Section {
                title: "Panel",
                rows: vec![
                    self.row(Field::PanelEnabled, "Panel", "The Spectre taskbar"),
                    self.row(Field::PanelPosition, "Position", "Screen edge it sits on"),
                    self.row(Field::PanelFloating, "Floating", "Leave a margin around it"),
                    self.row(Field::PanelOpacity, "Opacity", "Background transparency"),
                ],
            },
            Section {
                title: "Keyboard & Mouse",
                rows: vec![
                    self.row(Field::KeyboardLayout, "Keyboard layout", "Which letters the keys type"),
                    self.row(Field::RepeatDelay, "Repeat delay", "How long a key waits before it repeats"),
                    self.row(Field::RepeatRate, "Repeat rate", "Letters per second while held"),
                    self.row(Field::PointerSpeed, "Pointer speed", "How fast the mouse moves"),
                    self.row(Field::NaturalScroll, "Natural scrolling", "Content follows the fingers"),
                    self.row(Field::TapToClick, "Tap to click", "On a touchpad"),
                    self.row(Field::LeftHanded, "Left handed", "Swap the mouse buttons"),
                    self.row(Field::FocusFollowsMouse, "Focus follows mouse", "The window under the pointer takes the keys"),
                ],
            },
            Section {
                title: "Screen & Lock",
                rows: vec![
                    self.row(Field::BlankAfter, "Screen off after", "Time without keyboard or mouse"),
                    self.row(Field::LockAfter, "Lock after", "Asks for your password to come back"),
                ],
            },
            Section {
                title: "Terminal",
                rows: vec![
                    self.row(Field::TerminalFontSize, "Text size", "Font size in the Spectre terminal"),
                    self.row(Field::TerminalScrollback, "History", "Lines kept to scroll back through"),
                ],
            },
            Section {
                title: "About",
                rows: vec![self.row(Field::Reset, "Factory reset", "Back to the shipped settings")],
            },
        ]
    }

    fn display_rows(&self) -> Vec<Row> {
        let several = self.screens.len() > 1;
        let mut rows = Vec::new();
        if several {
            rows.push(self.row(Field::ScreenChoice, "Screen", "Which screen the rows below change"));
        }
        rows.push(self.row(Field::Resolution, "Resolution", "Mode the output is driven at"));
        rows.push(self.row(Field::OutputScale, "Scale", "Logical pixels per device pixel"));
        if several {
            rows.push(self.row(Field::ScreenPlace, "Position", "Place in the row, from the left"));
            rows.push(self.row(Field::ScreenOn, "Turned on", "Off leaves the screen dark"));
        }
        rows
    }

    fn row(&self, field: Field, label: &'static str, help: &'static str) -> Row {
        Row { field, label, help, control: self.control(field) }
    }

    fn control(&self, field: Field) -> Control {
        let cfg = &self.config;
        let pattern = &cfg.theme.window_pattern;
        match field {
            Field::ScreenChoice => {
                let mut names = Vec::new();
                for screen in &self.screens {
                    names.push(screen_label(screen));
                }
                choice(names, self.chosen)
            }
            Field::ScreenPlace => {
                let mut places = Vec::new();
                for index in 0..self.screens.len() {
                    places.push(place_label(index, self.screens.len()));
                }
                choice(places, self.place_index())
            }
            Field::ScreenOn => {
                let on = match self.chosen_name() {
                    Some(name) => cfg.display.is_on(&name),
                    None => true,
                };
                Control::Toggle(on)
            }
            Field::Resolution => choice(self.resolutions.clone(), self.resolution_index()),
            Field::OutputScale => Control::Slider {
                value: ((self.current_scale() - MIN_SCALE) / (MAX_SCALE - MIN_SCALE)) as f32,
                label: format!("{:.2}x", self.current_scale()),
            },
            Field::Profile => choice(
                Profile::ALL.iter().map(|p| p.label().to_owned()).collect(),
                Profile::ALL.iter().position(|p| *p == cfg.general.profile).unwrap_or(0),
            ),
            Field::Wallpaper => choice(
                self.wallpapers.iter().map(|w| wallpaper_label(w.as_deref())).collect(),
                self.wallpaper_index(),
            ),
            Field::WallpaperMode => choice(
                MODES.iter().map(|(_, name)| (*name).to_owned()).collect(),
                MODES.iter().position(|(m, _)| *m == cfg.desktop.wallpaper_mode).unwrap_or(0),
            ),
            Field::CornerRadius => pixels(cfg.theme.metrics.corner_radius, MAX_RADIUS),
            Field::TitlebarHeight => pixels(cfg.theme.metrics.titlebar_height, MAX_TITLEBAR),
            Field::BorderWidth => pixels(cfg.theme.metrics.border_width, MAX_BORDER),

            Field::PatternKind => choice(
                KINDS.iter().map(|(_, name)| (*name).to_owned()).collect(),
                KINDS.iter().position(|(k, _)| *k == pattern.kind).unwrap_or(0),
            ),
            Field::PatternAnimated => Control::Toggle(pattern.animated),
            Field::PatternSpeed => percent(pattern.speed),
            Field::ColorCycle => Control::Toggle(pattern.color_cycle),
            Field::ColorSpeed => percent(pattern.color_speed),
            Field::PatternIntensity => percent(pattern.intensity),

            Field::Transition => choice(
                TRANSITIONS.iter().map(|(_, name)| (*name).to_owned()).collect(),
                TRANSITIONS
                    .iter()
                    .position(|(t, _)| *t == cfg.effects.workspace_transition)
                    .unwrap_or(0),
            ),
            Field::Blur => Control::Toggle(cfg.effects.blur),
            Field::Shadows => Control::Toggle(cfg.effects.shadows),
            Field::RoundedCorners => Control::Toggle(cfg.effects.rounded_corners),
            Field::WindowAnimations => Control::Toggle(cfg.effects.window_animations),
            Field::AnimationSpeed => percent(cfg.effects.animation_speed / MAX_SPEED),
            Field::PatternRate => choice(
                PATTERN_RATES.iter().map(|(_, name)| (*name).to_owned()).collect(),
                self.pattern_rate_index(),
            ),

            Field::PanelEnabled => Control::Toggle(cfg.panel.enabled),
            Field::PanelPosition => choice(
                POSITIONS.iter().map(|(_, name)| (*name).to_owned()).collect(),
                POSITIONS.iter().position(|(p, _)| *p == cfg.panel.position).unwrap_or(0),
            ),
            Field::PanelFloating => Control::Toggle(cfg.panel.floating),
            Field::PanelOpacity => percent(cfg.panel.opacity),

            Field::TerminalFontSize => {
                let size = cfg.terminal.font_size();
                Control::Slider {
                    value: (size - MIN_FONT_SIZE) / (MAX_FONT_SIZE - MIN_FONT_SIZE),
                    label: format!("{} px", size.round() as i32),
                }
            }
            Field::KeyboardLayout => {
                let options = layout_options(&cfg.input.keyboard.layout);
                let index = layout_index(&options, &cfg.input.keyboard.layout);
                choice(options.iter().map(|(_, name)| name.clone()).collect(), index)
            }
            Field::RepeatDelay => {
                let (delay, _) = cfg.input.keyboard.sane_repeat();
                let span = (MAX_REPEAT_DELAY - MIN_REPEAT_DELAY) as f32;
                Control::Slider {
                    value: (delay.clamp(MIN_REPEAT_DELAY, MAX_REPEAT_DELAY) - MIN_REPEAT_DELAY) as f32 / span,
                    label: format!("{delay} ms"),
                }
            }
            Field::RepeatRate => {
                let (_, rate) = cfg.input.keyboard.sane_repeat();
                let span = (MAX_REPEAT_RATE - MIN_REPEAT_RATE) as f32;
                Control::Slider {
                    value: (rate.clamp(MIN_REPEAT_RATE, MAX_REPEAT_RATE) - MIN_REPEAT_RATE) as f32 / span,
                    label: format!("{rate} / s"),
                }
            }
            Field::PointerSpeed => {
                let speed = cfg.input.pointer.sane_accel() as f32;
                Control::Slider {
                    value: (speed + 1.0) / 2.0,
                    label: format!("{:+}%", (speed * 100.0).round() as i32),
                }
            }
            Field::NaturalScroll => Control::Toggle(cfg.input.pointer.natural_scroll),
            Field::TapToClick => Control::Toggle(cfg.input.pointer.tap_to_click),
            Field::LeftHanded => Control::Toggle(cfg.input.pointer.left_handed),
            Field::FocusFollowsMouse => Control::Toggle(cfg.input.pointer.focus_follows_mouse),
            Field::BlankAfter => choice(
                BLANK_TIMES.iter().map(|(_, name)| (*name).to_owned()).collect(),
                closest_index(&BLANK_TIMES, cfg.session.blank_after),
            ),
            Field::LockAfter => choice(
                LOCK_TIMES.iter().map(|(_, name)| (*name).to_owned()).collect(),
                closest_index(&LOCK_TIMES, cfg.session.lock_after),
            ),
            Field::TerminalScrollback => choice(
                SCROLLBACKS.iter().map(|(_, name)| (*name).to_owned()).collect(),
                self.scrollback_index(),
            ),

            Field::Reset => Control::Button { label: String::from("Reset") },
        }
    }

    fn resolution_index(&self) -> usize {
        let current = self.current_resolution();
        self.resolutions
            .iter()
            .position(|r| r.eq_ignore_ascii_case(&current))
            .unwrap_or(0)
    }

    fn pattern_rate_index(&self) -> usize {
        let wanted = self.config.effects.pattern_frames_per_second;
        let mut best = 0;
        for (index, (frames, _)) in PATTERN_RATES.iter().enumerate() {
            let closer = frames.abs_diff(wanted) < PATTERN_RATES[best].0.abs_diff(wanted);
            if closer {
                best = index;
            }
        }
        best
    }

    fn scrollback_index(&self) -> usize {
        let lines = self.config.terminal.scrollback;
        let mut best = 0;
        for (index, (value, _)) in SCROLLBACKS.iter().enumerate() {
            let closer = value.abs_diff(lines) < SCROLLBACKS[best].0.abs_diff(lines);
            if closer {
                best = index;
            }
        }
        best
    }

    fn wallpaper_index(&self) -> usize {
        self.wallpapers
            .iter()
            .position(|w| w.as_deref() == self.config.desktop.wallpaper.as_deref())
            .unwrap_or(0)
    }

    pub fn step(&mut self, field: Field, delta: i32) -> bool {
        let before = self.config.clone();
        match field {
            Field::ScreenChoice => {
                self.chosen = wrap(self.screens.len(), self.chosen, delta);
                let screens = self.screens.clone();
                self.set_screens(&screens);
            }
            Field::ScreenPlace => {
                let Some(name) = self.chosen_name() else {
                    return false;
                };
                let place = wrap(self.screens.len(), self.place_index(), delta);
                let names = self.screen_names();
                self.config.display.move_screen(&names, &name, place);
            }
            Field::ScreenOn => {
                let Some(name) = self.chosen_name() else {
                    return false;
                };
                let turning_on = !self.config.display.is_on(&name);
                let mut others_on = 0;
                for other in self.screen_names() {
                    if other != name && self.config.display.is_on(&other) {
                        others_on += 1;
                    }
                }
                if !turning_on && others_on == 0 {
                    return false;
                }
                self.config.display.screen_mut(&name).on = Some(turning_on);
            }
            Field::Resolution => {
                let index = wrap(self.resolutions.len(), self.resolution_index(), delta);
                self.set_resolution(self.resolutions[index].clone());
            }
            Field::OutputScale => {
                let scale = (self.current_scale() + delta as f64 * 0.25).clamp(MIN_SCALE, MAX_SCALE);
                self.set_scale((scale * 100.0).round() / 100.0);
            }
            Field::Profile => {
                let index = cycle(&Profile::ALL, self.control_index(field), delta);
                self.config.general.profile = Profile::ALL[index];
                if let Some(effects) = self.config.general.profile.effects() {
                    self.config.effects = effects;
                }
            }
            Field::Wallpaper => {
                let index = wrap(self.wallpapers.len(), self.wallpaper_index(), delta);
                self.config.desktop.wallpaper = self.wallpapers[index].clone();
            }
            Field::WallpaperMode => {
                let index = cycle(&MODES, self.control_index(field), delta);
                self.config.desktop.wallpaper_mode = MODES[index].0;
            }
            Field::CornerRadius => {
                self.config.theme.metrics.corner_radius =
                    nudge(self.config.theme.metrics.corner_radius, delta, MAX_RADIUS)
            }
            Field::TitlebarHeight => {
                self.config.theme.metrics.titlebar_height =
                    nudge(self.config.theme.metrics.titlebar_height, delta * 2, MAX_TITLEBAR)
            }
            Field::BorderWidth => {
                self.config.theme.metrics.border_width =
                    nudge(self.config.theme.metrics.border_width, delta, MAX_BORDER)
            }

            Field::PatternKind => {
                let index = cycle(&KINDS, self.control_index(field), delta);
                self.set_patterns(|p| p.kind = KINDS[index].0);
            }
            Field::PatternAnimated => {
                let on = !self.config.theme.window_pattern.animated;
                self.set_patterns(|p| p.animated = on);
            }
            Field::PatternSpeed => {
                let value = step_unit(self.config.theme.window_pattern.speed, delta);
                self.set_patterns(|p| p.speed = value);
            }
            Field::ColorCycle => {
                let on = !self.config.theme.window_pattern.color_cycle;
                self.set_patterns(|p| p.color_cycle = on);
            }
            Field::ColorSpeed => {
                let value = step_unit(self.config.theme.window_pattern.color_speed, delta);
                self.set_patterns(|p| p.color_speed = value);
            }
            Field::PatternIntensity => {
                let value = step_unit(self.config.theme.window_pattern.intensity, delta);
                self.set_patterns(|p| p.intensity = value);
            }

            Field::Transition => {
                let index = cycle(&TRANSITIONS, self.control_index(field), delta);
                self.custom();
                self.config.effects.workspace_transition = TRANSITIONS[index].0;
            }
            Field::Blur => {
                self.custom();
                self.config.effects.blur = !self.config.effects.blur;
            }
            Field::Shadows => {
                self.custom();
                self.config.effects.shadows = !self.config.effects.shadows;
            }
            Field::RoundedCorners => {
                self.custom();
                self.config.effects.rounded_corners = !self.config.effects.rounded_corners;
            }
            Field::WindowAnimations => {
                self.custom();
                self.config.effects.window_animations = !self.config.effects.window_animations;
            }
            Field::AnimationSpeed => {
                self.custom();
                let value = step_unit(self.config.effects.animation_speed / MAX_SPEED, delta);
                self.config.effects.animation_speed = (value * MAX_SPEED).max(0.1);
            }
            Field::PatternRate => {
                let index = cycle(&PATTERN_RATES, self.pattern_rate_index(), delta);
                self.custom();
                self.config.effects.pattern_frames_per_second = PATTERN_RATES[index].0;
            }

            Field::PanelEnabled => self.config.panel.enabled = !self.config.panel.enabled,
            Field::PanelPosition => {
                let index = cycle(&POSITIONS, self.control_index(field), delta);
                self.config.panel.position = POSITIONS[index].0;
            }
            Field::PanelFloating => self.config.panel.floating = !self.config.panel.floating,
            Field::PanelOpacity => {
                self.config.panel.opacity = step_unit(self.config.panel.opacity, delta).max(0.1)
            }

            Field::TerminalFontSize => {
                let size = self.config.terminal.font_size() + delta as f32;
                self.config.terminal.font_size = size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
            }
            Field::KeyboardLayout => {
                let options = layout_options(&self.config.input.keyboard.layout);
                let now = layout_index(&options, &self.config.input.keyboard.layout);
                let index = wrap(options.len(), now, delta);
                self.config.input.keyboard.layout = options[index].0.clone();
                self.config.input.keyboard.variant.clear();
            }
            Field::RepeatDelay => {
                let (delay, _) = self.config.input.keyboard.sane_repeat();
                let moved = delay as i64 + delta as i64 * 50;
                self.config.input.keyboard.repeat_delay =
                    moved.clamp(MIN_REPEAT_DELAY as i64, MAX_REPEAT_DELAY as i64) as u32;
            }
            Field::RepeatRate => {
                let (_, rate) = self.config.input.keyboard.sane_repeat();
                let moved = rate as i64 + delta as i64 * 5;
                self.config.input.keyboard.repeat_rate =
                    moved.clamp(MIN_REPEAT_RATE as i64, MAX_REPEAT_RATE as i64) as u32;
            }
            Field::PointerSpeed => {
                let speed = self.config.input.pointer.sane_accel() + delta as f64 * 0.1;
                self.config.input.pointer.accel_speed = (speed.clamp(-1.0, 1.0) * 20.0).round() / 20.0;
            }
            Field::NaturalScroll => {
                self.config.input.pointer.natural_scroll = !self.config.input.pointer.natural_scroll
            }
            Field::TapToClick => {
                self.config.input.pointer.tap_to_click = !self.config.input.pointer.tap_to_click
            }
            Field::LeftHanded => {
                self.config.input.pointer.left_handed = !self.config.input.pointer.left_handed
            }
            Field::FocusFollowsMouse => {
                let on = !self.config.input.pointer.focus_follows_mouse;
                self.config.input.pointer.focus_follows_mouse = on;
            }
            Field::BlankAfter => {
                let now = closest_index(&BLANK_TIMES, self.config.session.blank_after);
                let index = cycle(&BLANK_TIMES, now, delta);
                self.config.session.blank_after = BLANK_TIMES[index].0;
            }
            Field::LockAfter => {
                let now = closest_index(&LOCK_TIMES, self.config.session.lock_after);
                let index = cycle(&LOCK_TIMES, now, delta);
                self.config.session.lock_after = LOCK_TIMES[index].0;
            }
            Field::TerminalScrollback => {
                let index = cycle(&SCROLLBACKS, self.scrollback_index(), delta);
                self.config.terminal.scrollback = SCROLLBACKS[index].0;
            }

            Field::Reset => {}
        }
        before != self.config
    }

    pub fn reset(&mut self) -> bool {
        let before = self.config.clone();
        self.config = Config::default();
        before != self.config
    }

    fn custom(&mut self) {
        self.config.general.profile = Profile::Custom;
    }

    fn set_patterns(&mut self, edit: impl Fn(&mut spectre_theme::Pattern)) {
        edit(&mut self.config.theme.window_pattern);
        edit(&mut self.config.theme.panel_pattern);
        edit(&mut self.config.theme.desktop_pattern.0);
    }

    fn control_index(&self, field: Field) -> usize {
        match self.control(field) {
            Control::Choice { index, .. } => index,
            _ => 0,
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let path = Config::active_path().ok_or("no configuration directory")?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        }
        let text = self.config.to_toml().map_err(|e| format!("{e}"))?;
        std::fs::write(&path, text).map_err(|e| e.to_string())?;
        Ok(path)
    }
}

pub const AUTO: &str = "Auto";
const MIN_SCALE: f64 = 0.5;
const MAX_SCALE: f64 = 3.0;

const MAX_RADIUS: u32 = 24;
const MAX_TITLEBAR: u32 = 48;
const MAX_BORDER: u32 = 6;
const MAX_SPEED: f32 = 2.0;

const MODES: [(WallpaperMode, &str); 4] = [
    (WallpaperMode::Fill, "Fill"),
    (WallpaperMode::Fit, "Fit"),
    (WallpaperMode::Stretch, "Stretch"),
    (WallpaperMode::Center, "Centre"),
];

const KINDS: [(PatternKind, &str); 3] = [
    (PatternKind::Topographic, "Topographic"),
    (PatternKind::Grid, "Grid"),
    (PatternKind::None, "None"),
];

const TRANSITIONS: [(WorkspaceTransition, &str); 6] = [
    (WorkspaceTransition::None, "None"),
    (WorkspaceTransition::Fade, "Fade"),
    (WorkspaceTransition::Slide, "Slide"),
    (WorkspaceTransition::Depth, "Depth"),
    (WorkspaceTransition::Cube, "Cube"),
    (WorkspaceTransition::Coverflow, "Coverflow"),
];

const MIN_REPEAT_DELAY: u32 = 150;
const MAX_REPEAT_DELAY: u32 = 1000;
const MIN_REPEAT_RATE: u32 = 5;
const MAX_REPEAT_RATE: u32 = 60;

const LAYOUTS: [(&str, &str); 23] = [
    ("", "System default"),
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("de", "German"),
    ("at", "Austrian"),
    ("ch", "Swiss"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("pt", "Portuguese"),
    ("br", "Portuguese (Brazil)"),
    ("nl", "Dutch"),
    ("se", "Swedish"),
    ("no", "Norwegian"),
    ("dk", "Danish"),
    ("fi", "Finnish"),
    ("pl", "Polish"),
    ("cz", "Czech"),
    ("hu", "Hungarian"),
    ("tr", "Turkish"),
    ("ru", "Russian"),
    ("ua", "Ukrainian"),
    ("jp", "Japanese"),
];

fn layout_options(current: &str) -> Vec<(String, String)> {
    let mut options: Vec<(String, String)> =
        LAYOUTS.iter().map(|(code, name)| ((*code).to_owned(), (*name).to_owned())).collect();
    let current = current.trim();
    if !current.is_empty() && !options.iter().any(|(code, _)| code == current) {
        options.push((current.to_owned(), current.to_owned()));
    }
    options
}

fn layout_index(options: &[(String, String)], current: &str) -> usize {
    options.iter().position(|(code, _)| code == current.trim()).unwrap_or(0)
}

const BLANK_TIMES: [(u32, &str); 7] = [
    (0, "Never"),
    (60, "1 minute"),
    (120, "2 minutes"),
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
];

const LOCK_TIMES: [(u32, &str); 6] = [
    (0, "Never"),
    (300, "5 minutes"),
    (600, "10 minutes"),
    (900, "15 minutes"),
    (1800, "30 minutes"),
    (3600, "1 hour"),
];

fn closest_index(options: &[(u32, &str)], wanted: u32) -> usize {
    let mut best = 0;
    for (index, (value, _)) in options.iter().enumerate() {
        if value.abs_diff(wanted) < options[best].0.abs_diff(wanted) {
            best = index;
        }
    }
    best
}

const SCROLLBACKS: [(u32, &str); 5] = [
    (1_000, "1000 lines"),
    (5_000, "5000 lines"),
    (10_000, "10000 lines"),
    (50_000, "50000 lines"),
    (200_000, "200000 lines"),
];

const POSITIONS: [(PanelPosition, &str); 4] = [
    (PanelPosition::Bottom, "Bottom"),
    (PanelPosition::Top, "Top"),
    (PanelPosition::Left, "Left"),
    (PanelPosition::Right, "Right"),
];

fn choice(options: Vec<String>, index: usize) -> Control {
    Control::Choice { index, options }
}

fn percent(value: f32) -> Control {
    let value = value.clamp(0.0, 1.0);
    Control::Slider { value, label: format!("{}%", (value * 100.0).round() as i32) }
}

fn pixels(value: u32, max: u32) -> Control {
    Control::Slider { value: value as f32 / max as f32, label: format!("{value} px") }
}

fn wallpaper_label(path: Option<&std::path::Path>) -> String {
    match path {
        None => String::from("None"),
        Some(path) => path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string()),
    }
}

fn cycle<T>(options: &[T], index: usize, delta: i32) -> usize {
    wrap(options.len(), index, delta)
}

fn screen_label(screen: &spectre_ipc::Output) -> String {
    if !screen.on {
        return format!("{} (off)", screen.name);
    }
    match screen.current {
        Some(mode) => format!("{} ({}x{})", screen.name, mode.width, mode.height),
        None => screen.name.clone(),
    }
}

fn place_label(index: usize, count: usize) -> String {
    if index == 0 {
        return String::from("Leftmost");
    }
    if index + 1 == count {
        return String::from("Rightmost");
    }
    format!("{} from the left", index + 1)
}

fn wrap(len: usize, index: usize, delta: i32) -> usize {
    if len == 0 {
        return 0;
    }
    (index as i64 + delta as i64).rem_euclid(len as i64) as usize
}

fn step_unit(value: f32, delta: i32) -> f32 {
    (value + delta as f32 * 0.05).clamp(0.0, 1.0)
}

fn nudge(value: u32, delta: i32, max: u32) -> u32 {
    (value as i64 + delta as i64).clamp(0, max as i64) as u32
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            config: Config::default(),
            wallpapers: vec![None],
            resolutions: vec![AUTO.to_owned()],
            screens: Vec::new(),
            chosen: 0,
        }
    }

    fn mode(width: i32, height: i32, refresh: u32) -> spectre_ipc::Mode {
        spectre_ipc::Mode { width, height, refresh }
    }

    fn screen(name: &str, modes: Vec<spectre_ipc::Mode>) -> spectre_ipc::Output {
        let current = modes.first().copied();
        spectre_ipc::Output { name: name.to_owned(), modes, current, scale: 1.0, on: true }
    }

    fn two_screens() -> Settings {
        let mut s = settings();
        s.set_screens(&[
            screen("DP-1", vec![mode(2560, 1440, 144), mode(1920, 1080, 60)]),
            screen("HDMI-A-1", vec![mode(1280, 720, 60)]),
        ]);
        s
    }

    fn fields(section: &Section) -> Vec<Field> {
        section.rows.iter().map(|row| row.field).collect()
    }

    #[test]
    fn one_screen_keeps_the_short_display_page() {
        let mut s = settings();
        s.set_screens(&[screen("DP-1", vec![mode(1920, 1080, 60)])]);
        let display = &s.sections()[0];
        assert_eq!(fields(display), vec![Field::Resolution, Field::OutputScale]);
    }

    #[test]
    fn two_screens_can_be_chosen_and_placed() {
        let s = two_screens();
        let display = &s.sections()[0];
        assert_eq!(
            fields(display),
            vec![
                Field::ScreenChoice,
                Field::Resolution,
                Field::OutputScale,
                Field::ScreenPlace,
                Field::ScreenOn
            ]
        );
        assert!(s.resolutions.contains(&String::from("2560x1440@144")));
    }

    #[test]
    fn each_screen_keeps_its_own_resolution_and_scale() {
        let mut s = two_screens();
        assert!(s.step(Field::Resolution, 1));
        assert!(s.step(Field::OutputScale, 1));
        assert!(!s.step(Field::ScreenChoice, 1), "choosing a screen changes nothing on disk");
        assert_eq!(s.resolutions, vec![String::from("Auto"), String::from("1280x720@60")]);
        assert!(s.step(Field::Resolution, 1));

        let display = &s.config.display;
        assert_eq!(display.resolution_for("DP-1"), "2560x1440@144");
        assert_eq!(display.scale_for("DP-1"), 1.25);
        assert_eq!(display.resolution_for("HDMI-A-1"), "1280x720@60");
        assert_eq!(display.scale_for("HDMI-A-1"), 1.0);
        assert_eq!(display.resolution, "auto", "the default for other screens stays");
    }

    #[test]
    fn a_screen_can_be_turned_off_but_never_the_last_one() {
        let mut s = two_screens();
        assert!(s.step(Field::ScreenOn, 1));
        assert!(!s.config.display.is_on("DP-1"));
        s.step(Field::ScreenChoice, 1);
        assert!(!s.step(Field::ScreenOn, 1), "the last screen that is on stays on");
        assert!(s.config.display.is_on("HDMI-A-1"));
        s.step(Field::ScreenChoice, 1);
        assert!(s.step(Field::ScreenOn, 1));
        assert!(s.config.display.is_on("DP-1"));
    }

    #[test]
    fn a_screen_that_is_off_says_so_in_the_list() {
        let mut off = screen("HDMI-A-1", vec![mode(1280, 720, 60)]);
        off.on = false;
        off.current = None;
        assert_eq!(screen_label(&off), "HDMI-A-1 (off)");
    }

    #[test]
    fn a_screen_can_move_to_the_left() {
        let mut s = two_screens();
        s.step(Field::ScreenChoice, 1);
        assert!(s.step(Field::ScreenPlace, -1));
        let names = vec![String::from("DP-1"), String::from("HDMI-A-1")];
        let ordered = s.config.display.left_to_right(&names);
        assert_eq!(ordered, vec![String::from("HDMI-A-1"), String::from("DP-1")]);
    }

    #[test]
    fn a_layout_is_picked_from_the_list_and_forgets_its_old_variant() {
        let mut s = settings();
        s.config.input.keyboard.layout = String::from("us");
        s.config.input.keyboard.variant = String::from("intl");
        assert!(s.step(Field::KeyboardLayout, 2));
        assert_eq!(s.config.input.keyboard.layout, "de");
        assert!(s.config.input.keyboard.variant.is_empty());
    }

    #[test]
    fn a_layout_written_by_hand_stays_in_the_list() {
        let options = layout_options("de,us");
        assert_eq!(options.last().map(|(code, _)| code.as_str()), Some("de,us"));
        assert_eq!(layout_index(&options, "de,us"), options.len() - 1);
        assert_eq!(layout_index(&layout_options(""), ""), 0, "empty means the system default");
    }

    #[test]
    fn the_pointer_speed_runs_from_slow_to_fast() {
        let mut s = settings();
        assert!(s.set_slider(Field::PointerSpeed, 0.0));
        assert_eq!(s.config.input.pointer.accel_speed, -1.0);
        assert!(s.set_slider(Field::PointerSpeed, 1.0));
        assert_eq!(s.config.input.pointer.accel_speed, 1.0);
        assert!(s.set_slider(Field::PointerSpeed, 0.5));
        assert_eq!(s.config.input.pointer.accel_speed, 0.0);
    }

    #[test]
    fn key_repeat_stays_in_a_sensible_range() {
        let mut s = settings();
        s.config.input.keyboard.repeat_delay = MAX_REPEAT_DELAY;
        s.step(Field::RepeatDelay, 5);
        assert_eq!(s.config.input.keyboard.repeat_delay, MAX_REPEAT_DELAY);
        s.config.input.keyboard.repeat_rate = MIN_REPEAT_RATE;
        s.step(Field::RepeatRate, -5);
        assert_eq!(s.config.input.keyboard.repeat_rate, MIN_REPEAT_RATE);
    }

    #[test]
    fn the_screen_off_time_steps_through_the_offered_choices() {
        let mut s = settings();
        s.config.session.blank_after = 300;
        assert!(s.step(Field::BlankAfter, 1));
        assert_eq!(s.config.session.blank_after, 600);
        assert!(s.step(Field::BlankAfter, -2));
        assert_eq!(s.config.session.blank_after, 120);
    }

    #[test]
    fn locking_can_be_switched_off_and_on_again() {
        let mut s = settings();
        s.config.session.lock_after = 0;
        assert!(s.step(Field::LockAfter, 1));
        assert_eq!(s.config.session.lock_after, 300);
        assert!(s.step(Field::LockAfter, -1));
        assert_eq!(s.config.session.lock_after, 0);
    }

    #[test]
    fn a_time_written_by_hand_shows_the_nearest_choice() {
        assert_eq!(closest_index(&BLANK_TIMES, 290), 3);
        assert_eq!(closest_index(&LOCK_TIMES, 7200), LOCK_TIMES.len() - 1);
    }

    #[test]
    fn every_section_has_rows_and_every_row_a_control() {
        let s = settings();
        let sections = s.sections();
        assert!(sections.len() >= 4);
        for section in sections {
            assert!(!section.rows.is_empty(), "{} is empty", section.title);
        }
    }

    #[test]
    fn toggling_a_row_flips_it_back_and_forth() {
        let mut s = settings();
        let before = s.config.theme.window_pattern.color_cycle;
        assert!(s.step(Field::ColorCycle, 1));
        assert_ne!(s.config.theme.window_pattern.color_cycle, before);
        assert!(s.step(Field::ColorCycle, 1));
        assert_eq!(s.config.theme.window_pattern.color_cycle, before);
    }

    #[test]
    fn the_pattern_is_edited_everywhere_it_is_drawn() {
        let mut s = settings();
        s.step(Field::PatternIntensity, 1);
        let window = s.config.theme.window_pattern.intensity;
        assert_eq!(s.config.theme.panel_pattern.intensity, window);
        assert_eq!(s.config.theme.desktop_pattern.0.intensity, window);
    }

    #[test]
    fn choices_wrap_in_both_directions() {
        let mut s = settings();
        s.config.general.profile = Profile::ALL[0];
        s.step(Field::Profile, -1);
        assert_eq!(s.config.general.profile, Profile::ALL[Profile::ALL.len() - 1]);
        s.step(Field::Profile, 1);
        assert_eq!(s.config.general.profile, Profile::ALL[0]);
    }

    #[test]
    fn sliders_stay_inside_their_range() {
        let mut s = settings();
        for _ in 0..40 {
            s.step(Field::PatternIntensity, 1);
        }
        assert_eq!(s.config.theme.window_pattern.intensity, 1.0);
        for _ in 0..40 {
            s.step(Field::PatternIntensity, -1);
        }
        assert_eq!(s.config.theme.window_pattern.intensity, 0.0);
    }

    #[test]
    fn editing_an_effect_moves_the_profile_to_custom() {
        let mut s = settings();
        s.config.general.profile = Profile::Balanced;
        s.step(Field::Blur, 1);
        assert_eq!(s.config.general.profile, Profile::Custom);
    }

    #[test]
    fn picking_a_profile_updates_the_effect_rows_it_prescribes() {
        let mut s = settings();
        s.config.general.profile = Profile::Custom;
        s.config.effects.blur = true;
        while s.config.general.profile != Profile::Performance {
            s.step(Field::Profile, 1);
        }
        assert!(!s.config.effects.blur, "Performance must win over the old switch");
    }

    #[test]
    fn a_step_that_changes_nothing_reports_nothing() {
        let mut s = settings();
        s.config.theme.window_pattern.intensity = 1.0;
        s.config.theme.panel_pattern.intensity = 1.0;
        s.config.theme.desktop_pattern.0.intensity = 1.0;
        assert!(!s.step(Field::PatternIntensity, 1), "already at the top");
    }

    #[test]
    fn metrics_never_go_negative() {
        let mut s = settings();
        for _ in 0..50 {
            s.step(Field::BorderWidth, -1);
        }
        assert_eq!(s.config.theme.metrics.border_width, 0);
    }

    #[test]
    fn the_resolution_list_always_offers_auto_first() {
        let mut s = settings();
        s.set_modes(&[mode(1920, 1080, 60), mode(1280, 720, 60)]);
        assert_eq!(s.resolutions[0], AUTO);
        assert!(s.resolutions.contains(&String::from("1920x1080@60")));
    }

    #[test]
    fn a_resolution_the_display_no_longer_offers_stays_selectable() {
        let mut s = settings();
        s.config.display.resolution = String::from("3840x2160@60");
        s.set_modes(&[mode(1920, 1080, 60)]);
        assert!(s.resolutions.contains(&String::from("3840x2160@60")));
        assert!(s.resolution_index() > 0);
    }

    #[test]
    fn stepping_the_resolution_writes_something_the_config_can_parse() {
        let mut s = settings();
        s.set_modes(&[mode(1920, 1080, 60)]);
        s.step(Field::Resolution, 1);
        assert_eq!(s.config.display.resolution, "1920x1080@60");
        let wanted = s.config.display.wanted_mode().unwrap();
        assert_eq!((wanted.width, wanted.height, wanted.refresh), (1920, 1080, Some(60)));
        s.step(Field::Resolution, -1);
        assert!(s.config.display.wanted_mode().is_none(), "back to Auto");
    }

    #[test]
    fn the_scale_moves_in_quarter_steps_and_stays_drivable() {
        let mut s = settings();
        s.step(Field::OutputScale, 1);
        assert_eq!(s.config.display.scale, 1.25);
        for _ in 0..40 {
            s.step(Field::OutputScale, -1);
        }
        assert_eq!(s.config.display.scale, 0.5);
    }

    #[test]
    fn a_slider_can_be_set_straight_to_a_value() {
        let mut s = settings();
        assert!(s.set_slider(Field::PatternIntensity, 0.5));
        assert_eq!(s.config.theme.window_pattern.intensity, 0.5);
    }

    #[test]
    fn a_value_outside_the_range_is_clamped_rather_than_wrapped() {
        let mut s = settings();
        s.set_slider(Field::PatternIntensity, 4.0);
        assert_eq!(s.config.theme.window_pattern.intensity, 1.0);
        s.set_slider(Field::PatternIntensity, -4.0);
        assert_eq!(s.config.theme.window_pattern.intensity, 0.0);
        s.set_slider(Field::PatternIntensity, f32::NAN);
        assert!(s.config.theme.window_pattern.intensity.is_finite(), "NaN must not get through");
    }

    #[test]
    fn setting_a_slider_that_is_not_one_changes_nothing() {
        let mut s = settings();
        let before = s.config.clone();
        assert!(!s.set_slider(Field::Blur, 1.0));
        assert!(!s.set_slider(Field::Profile, 1.0));
        assert_eq!(s.config, before);
    }

    #[test]
    fn setting_the_same_value_twice_reports_a_change_only_once() {
        let mut s = settings();
        assert!(s.set_slider(Field::PanelOpacity, 0.5));
        assert!(!s.set_slider(Field::PanelOpacity, 0.5));
    }

    #[test]
    fn a_slider_in_pixels_lands_on_whole_pixels() {
        let mut s = settings();
        s.set_slider(Field::CornerRadius, 0.5);
        let (_, max) = s.slider_range(Field::CornerRadius).unwrap();
        assert_eq!(s.config.theme.metrics.corner_radius, (max * 0.5).round() as u32);
    }

    #[test]
    fn every_slider_has_a_range_and_nothing_else_does() {
        let s = settings();
        for section in s.sections() {
            for row in section.rows {
                let is_slider = matches!(row.control, Control::Slider { .. });
                assert_eq!(
                    s.slider_range(row.field).is_some(),
                    is_slider,
                    "{} disagrees about being a slider",
                    row.label
                );
            }
        }
    }

    #[test]
    fn dragging_a_slider_reaches_both_ends() {
        let mut s = settings();
        s.set_slider(Field::PatternSpeed, 0.0);
        assert_eq!(s.config.theme.window_pattern.speed, 0.0);
        s.set_slider(Field::PatternSpeed, 1.0);
        assert_eq!(s.config.theme.window_pattern.speed, 1.0);
    }

    #[test]
    fn the_wallpaper_list_always_offers_none() {
        let s = Settings::new(Config::default());
        assert_eq!(s.wallpapers.first(), Some(&None));
    }

    #[test]
    fn a_hand_written_wallpaper_stays_selectable() {
        let mut config = Config::default();
        config.desktop.wallpaper = Some(PathBuf::from("/tmp/mine.png"));
        let s = Settings::new(config);
        assert!(s.wallpapers.contains(&Some(PathBuf::from("/tmp/mine.png"))));
        assert!(s.wallpaper_index() > 0);
    }

    #[test]
    fn a_reset_puts_back_the_shipped_settings() {
        let mut s = settings();
        s.step(Field::Blur, 1);
        s.step(Field::PanelPosition, 1);
        assert!(s.reset());
        assert_eq!(s.config, Config::default());
    }

    #[test]
    fn resetting_settings_that_were_never_changed_reports_nothing() {
        let mut s = settings();
        assert!(!s.reset());
    }

    #[test]
    fn a_reset_keeps_what_the_machine_offers() {
        let mut s = settings();
        s.wallpapers.push(Some(PathBuf::from("/tmp/a.png")));
        s.set_modes(&[mode(1920, 1080, 60)]);
        s.step(Field::Blur, 1);
        s.reset();
        assert!(s.wallpapers.contains(&Some(PathBuf::from("/tmp/a.png"))));
        assert!(s.resolutions.contains(&String::from("1920x1080@60")));
    }

    #[test]
    fn the_about_section_has_exactly_one_button() {
        let s = settings();
        let about = s.sections().into_iter().find(|section| section.title == "About").unwrap();
        let mut buttons = 0;
        for row in &about.rows {
            if let Control::Button { .. } = row.control {
                buttons += 1;
            }
        }
        assert_eq!(buttons, 1);
    }

    #[test]
    fn stepping_the_reset_row_changes_nothing_by_itself() {
        let mut s = settings();
        s.step(Field::Blur, 1);
        let before = s.config.clone();
        assert!(!s.step(Field::Reset, 1));
        assert_eq!(s.config, before);
    }
}
