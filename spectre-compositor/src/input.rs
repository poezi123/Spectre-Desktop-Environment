use smithay::backend::input::{
    AbsolutePositionEvent, Axis, AxisSource, ButtonState, Event, InputBackend, InputEvent,
    KeyboardKeyEvent, PointerAxisEvent, PointerButtonEvent, PointerMotionEvent,
};
use smithay::input::keyboard::{keysyms, FilterResult, Keysym, ModifiersState};
use smithay::input::pointer::{
    AxisFrame, ButtonEvent, CursorImageStatus, Focus, GrabStartData, MotionEvent, RelativeMotionEvent,
};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay::utils::{Point, SERIAL_COUNTER};
use smithay::wayland::keyboard_shortcuts_inhibit::KeyboardShortcutsInhibitorSeat;
use spectre_config::{Action, Keybind, Modifiers, Profile};

use crate::grabs::{resize_icon, MoveGrab, BTN_LEFT, BTN_RIGHT};
use crate::overview::CORNER_DWELL;
use crate::render::Part;
use crate::state::Spectre;

const DOUBLE_CLICK_MS: u32 = 400;

pub fn keysym_name(sym: Keysym) -> Option<String> {
    let name = smithay::input::keyboard::xkb::keysym_get_name(sym);
    (!name.is_empty() && name != "NoSymbol").then(|| name.to_ascii_lowercase())
}

impl From<&ModifiersState> for ModifiersExt {
    fn from(m: &ModifiersState) -> Self {
        ModifiersExt(Modifiers { logo: m.logo, ctrl: m.ctrl, alt: m.alt, shift: m.shift })
    }
}

pub struct ModifiersExt(pub Modifiers);

impl Spectre {
    pub fn handle_input<B: InputBackend>(&mut self, event: InputEvent<B>) {
        let woke_us = matches!(
            event,
            InputEvent::Keyboard { .. }
                | InputEvent::PointerMotion { .. }
                | InputEvent::PointerMotionAbsolute { .. }
                | InputEvent::PointerButton { .. }
                | InputEvent::PointerAxis { .. }
        );
        if woke_us {
            self.saw_activity();
        }
        match event {
            InputEvent::Keyboard { event } => self.on_key::<B>(event),
            InputEvent::PointerMotion { event } => self.on_pointer_motion::<B>(event),
            InputEvent::PointerMotionAbsolute { event } => {
                self.on_pointer_motion_absolute::<B>(event)
            }
            InputEvent::PointerButton { event } => self.on_pointer_button::<B>(event),
            InputEvent::PointerAxis { event } => self.on_pointer_axis::<B>(event),
            _ => {}
        }
    }

    fn on_key<B: InputBackend>(&mut self, event: B::KeyboardKeyEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let time = Event::time_msec(&event);
        let Some(keyboard) = self.seat.get_keyboard() else {
            return;
        };

        let action = keyboard.input::<Option<Action>, _>(
            self,
            event.key_code(),
            event.state(),
            serial,
            time,
            |state, modifiers, handle| {
                let sym = handle.raw_syms().first().copied().unwrap_or(handle.modified_sym());
                if state.locked() {
                    return FilterResult::Forward;
                }
                if state.share_pick.is_some() {
                    let pressed = event.state() == smithay::backend::input::KeyState::Pressed;
                    if pressed && sym.raw() == keysyms::KEY_Escape {
                        state.finish_share_pick(None, None);
                    }
                    return FilterResult::Intercept(None);
                }
                if state.region.is_some() {
                    let pressed = event.state() == smithay::backend::input::KeyState::Pressed;
                    if pressed && sym.raw() == keysyms::KEY_Escape {
                        state.region = None;
                        state.mark_dirty();
                    }
                    return FilterResult::Intercept(None);
                }
                if state.overview.is_some() {
                    if event.state() == smithay::backend::input::KeyState::Pressed {
                        state.pending_overview_key = Some(sym);
                    }
                    return FilterResult::Intercept(None);
                }
                if state.window_menu.is_some() {
                    if event.state() == smithay::backend::input::KeyState::Pressed {
                        state.pending_menu_key = Some(sym);
                    }
                    return FilterResult::Intercept(None);
                }
                if state.seat.keyboard_shortcuts_inhibited() {
                    return FilterResult::Forward;
                }
                let is_logo =
                    matches!(sym.raw(), keysyms::KEY_Super_L | keysyms::KEY_Super_R);

                if event.state() != smithay::backend::input::KeyState::Pressed {
                    if is_logo && std::mem::take(&mut state.logo_armed) {
                        return FilterResult::Intercept(Some(Action::ToggleLauncher));
                    }
                    return FilterResult::Forward;
                }

                state.logo_armed =
                    is_logo && !modifiers.ctrl && !modifiers.alt && !modifiers.shift;

                if sym.raw() == keysyms::KEY_NoSymbol {
                    return FilterResult::Forward;
                }
                let Some(name) = keysym_name(sym) else {
                    return FilterResult::Forward;
                };

                let bind = Keybind::new(ModifiersExt::from(modifiers).0, name);
                match state.keybinds.get(&bind).cloned() {
                    Some(action) => FilterResult::Intercept(Some(action)),
                    None => FilterResult::Forward,
                }
            },
        );

        if let Some(sym) = self.pending_overview_key.take() {
            self.overview_key(sym);
        }
        if let Some(sym) = self.pending_menu_key.take() {
            self.menu_key(sym);
        }
        if let Some(action) = action.flatten() {
            self.run_action(action);
        }
    }

    fn menu_key(&mut self, sym: Keysym) {
        match sym.raw() {
            keysyms::KEY_Escape => self.close_window_menu(),
            keysyms::KEY_Up => {
                if let Some(menu) = self.window_menu.as_mut() {
                    menu.step(-1);
                }
                self.mark_dirty();
            }
            keysyms::KEY_Down => {
                if let Some(menu) = self.window_menu.as_mut() {
                    menu.step(1);
                }
                self.mark_dirty();
            }
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                let mut hovered = None;
                if let Some(menu) = self.window_menu.as_ref() {
                    hovered = menu.hovered;
                }
                if let Some(index) = hovered {
                    self.activate_menu_item(index);
                }
            }
            _ => {}
        }
    }

    fn overview_key(&mut self, sym: Keysym) {
        let now = std::time::Instant::now();
        match sym.raw() {
            keysyms::KEY_Escape => self.close_overview(None),
            keysyms::KEY_Left => {
                if let Some(overview) = self.overview.as_mut() {
                    overview.step(-1, now);
                }
            }
            keysyms::KEY_Right => {
                if let Some(overview) = self.overview.as_mut() {
                    overview.step(1, now);
                }
            }
            keysyms::KEY_Return | keysyms::KEY_KP_Enter | keysyms::KEY_space => {
                let chosen = self.overview.as_ref().map(|overview| overview.front(now));
                self.close_overview(chosen);
            }
            _ => {}
        }
        self.mark_dirty();
    }

    fn forget_cursor_of_old_surface(&mut self, surface: Option<&WlSurface>) {
        if self.pointer_surface.as_ref() == surface {
            return;
        }
        self.pointer_surface = surface.cloned();
        self.cursor_status = CursorImageStatus::default_named();
    }

    fn pointer_in_hot_corner(&self) -> bool {
        let Some(output) = self.active_output() else {
            return false;
        };
        let Some(area) = self.workspaces.output_geometry(&output) else {
            return false;
        };
        let pointer = self.pointer_position();
        let right = (area.loc.x + area.size.w) as f64;
        let top = area.loc.y as f64;
        pointer.x >= right - 2.0 && pointer.y <= top + 1.0
    }

    fn watch_hot_corner(&mut self) {
        if self.locked() {
            return;
        }
        if !self.pointer_in_hot_corner() {
            self.corner_armed = false;
            return;
        }
        if self.corner_armed || self.overview.is_some() {
            return;
        }
        self.corner_armed = true;
        let timer = Timer::from_duration(CORNER_DWELL);
        let inserted = self.loop_handle.insert_source(timer, |_, _, state| {
            if state.corner_armed && state.pointer_in_hot_corner() {
                state.open_overview();
            }
            TimeoutAction::Drop
        });
        if let Err(err) = inserted {
            tracing::warn!(?err, "could not time the hot corner");
        }
    }

    fn turn_the_volume(&mut self, step: i32) {
        crate::with_default_child_signal(|| spectre_status::Sound::change(step));
        self.show_the_volume();
    }

    fn toggle_the_sound(&mut self) {
        crate::with_default_child_signal(spectre_status::Sound::toggle_mute);
        self.show_the_volume();
    }

    fn show_the_volume(&mut self) {
        let Some(sound) = crate::with_default_child_signal(spectre_status::Sound::read) else {
            return;
        };
        let what = crate::osd::What::Volume;
        self.osd = Some(crate::osd::Osd::new(what, sound.percent, sound.muted));
        self.mark_dirty();
    }

    fn turn_the_brightness(&mut self, step: i32) {
        crate::with_default_child_signal(|| spectre_status::Brightness::change(step));
        let Some(brightness) = spectre_status::Brightness::read() else {
            return;
        };
        let what = crate::osd::What::Brightness;
        self.osd = Some(crate::osd::Osd::new(what, brightness.percent, false));
        self.mark_dirty();
    }

    fn start_region(&mut self) {
        let at = self.pointer_position().to_i32_round();
        self.region = Some(crate::region::Pick::new(at));
        self.mark_dirty();
    }

    fn region_pointer_moved(&mut self) {
        let at = self.pointer_position().to_i32_round();
        if let Some(pick) = self.region.as_mut() {
            pick.moved(at);
        }
        self.mark_dirty();
    }

    fn region_button(&mut self, button: u32, state: ButtonState) {
        if button != BTN_LEFT {
            if state == ButtonState::Pressed {
                self.region = None;
                self.mark_dirty();
            }
            return;
        }
        let at = self.pointer_position().to_i32_round();
        let Some(pick) = self.region.as_mut() else {
            return;
        };
        match state {
            ButtonState::Pressed => pick.begin(at),
            ButtonState::Released => {
                let area = pick.area();
                self.region = None;
                match area {
                    Some(area) => self.want_screenshot(crate::screenshot::Wish::Region(area)),
                    None => tracing::debug!("the picked area was too small for a picture"),
                }
            }
        }
        self.mark_dirty();
    }

    fn overview_pointer_moved(&mut self) {
        let x = self.pointer_position().x;
        let mut width = 1.0;
        if let Some(output) = self.active_output() {
            if let Some(area) = self.workspaces.output_geometry(&output) {
                width = area.size.w as f64;
            }
        }
        if let Some(overview) = self.overview.as_mut() {
            overview.drag_to(x, width);
        }
        self.mark_dirty();
    }

    fn overview_button(&mut self, button: u32, state: ButtonState) {
        let now = std::time::Instant::now();
        if button != BTN_LEFT {
            if state == ButtonState::Pressed {
                self.close_overview(None);
            }
            return;
        }
        let x = self.pointer_position().x;
        let mut width = 1.0;
        if let Some(output) = self.active_output() {
            if let Some(area) = self.workspaces.output_geometry(&output) {
                width = area.size.w as f64;
            }
        }
        let Some(overview) = self.overview.as_mut() else {
            return;
        };
        let chosen = match state {
            ButtonState::Pressed => {
                overview.press(x, now);
                None
            }
            ButtonState::Released => overview.release(x, width, now),
        };
        if let Some(index) = chosen {
            self.close_overview(Some(index));
        }
        self.mark_dirty();
    }

    pub fn run_action(&mut self, action: Action) {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as Top;

        match action {
            Action::Spawn { command } => self.launch(&command),
            Action::Terminal => {
                let command = self.config.terminal.command().to_owned();
                self.launch(&command);
            }
            Action::CloseWindow => self.close_focused(),
            Action::Quit => self.stop(),
            Action::FocusNext => self.cycle_focus(true),
            Action::FocusPrev => self.cycle_focus(false),
            Action::FocusDirection { direction } => self.focus_direction(direction),
            Action::MoveDirection { direction } => self.move_direction(direction),
            Action::ToggleMaximize => {
                if let Some(window) = self.focus.clone() {
                    let on = self.focused_has_state(Top::Maximized);
                    self.set_maximized(&window, !on);
                }
            }
            Action::ToggleFullscreen => {
                if let Some(window) = self.focus.clone() {
                    let on = self.focused_has_state(Top::Fullscreen);
                    self.set_fullscreen(&window, !on);
                }
            }
            Action::Minimize => {
                if let Some(window) = self.focus.clone() {
                    self.minimize(&window);
                }
            }
            Action::SnapLeft => self.snap_focused(spectre_config::Direction::Left),
            Action::SnapRight => self.snap_focused(spectre_config::Direction::Right),
            Action::ShowDesktop => self.toggle_show_desktop(),
            Action::Workspace { index } => {
                self.switch_workspace(index.saturating_sub(1) as usize);
            }
            Action::MoveToWorkspace { index } => {
                if let Some(window) = self.focus.clone() {
                    let target = index.saturating_sub(1) as usize;
                    if self.workspaces.move_window(&window, target) {
                        let next = self.workspaces.active().elements().last().cloned();
                        self.focus_window(next.as_ref());
                        self.mark_dirty();
                    }
                }
            }
            Action::NextWorkspace => {
                self.switch_workspace_relative(1);
            }
            Action::PrevWorkspace => {
                self.switch_workspace_relative(-1);
            }
            Action::MoveToNextWorkspace => self.carry_window(1),
            Action::MoveToPrevWorkspace => self.carry_window(-1),
            Action::ToggleAnimations => self.toggle_animations(),
            Action::CycleProfile => self.cycle_profile(),
            Action::ToggleLauncher => self.toggle_launcher(),
            Action::LockSession => self.lock_session(),
            Action::VolumeUp => self.turn_the_volume(5),
            Action::VolumeDown => self.turn_the_volume(-5),
            Action::VolumeMute => self.toggle_the_sound(),
            Action::BrightnessUp => self.turn_the_brightness(10),
            Action::BrightnessDown => self.turn_the_brightness(-10),
            Action::Screenshot => self.want_screenshot(crate::screenshot::Wish::Screen),
            Action::ScreenshotWindow => self.want_screenshot(crate::screenshot::Wish::Window),
            Action::ScreenshotRegion => self.start_region(),
        }
    }

    fn toggle_animations(&mut self) {
        let on = self.config.effects.window_animations;
        self.config.effects.window_animations = !on;
        self.config.general.profile = Profile::Custom;
        self.config.theme = if on {
            self.config.theme.clone().without_animation()
        } else {
            spectre_theme::Theme::default()
        };
        tracing::info!(animations = !on, "animation kill switch toggled");
        self.mark_dirty();
    }

    fn cycle_profile(&mut self) {
        let next = match self.config.general.profile {
            Profile::Performance => Profile::Balanced,
            Profile::Balanced => Profile::Spectre,
            _ => Profile::Performance,
        };
        self.config.general.profile = next;
        if let Some(effects) = next.effects() {
            self.config.effects = effects;
        }
        self.config.theme = next.apply_to_theme(spectre_theme::Theme::default());
        tracing::info!(profile = next.label(), "performance profile changed");
        self.mark_dirty();
    }

    pub fn spawn(&self, command: &str) {
        let _ = self.spawn_pid(command);
    }

    pub fn launch(&mut self, command: &str) {
        self.start_xwayland_if_needed();
        let _ = self.spawn_pid(command);
    }

    pub fn spawn_pid(&self, command: &str) -> Option<u32> {
        let Some(argv) = shell_split(command) else {
            tracing::warn!(%command, "unbalanced quotes in spawn command");
            return None;
        };
        let (program, args) = argv.split_first()?;
        let program = sibling_program(program);

        let mut cmd = std::process::Command::new(&program);
        if let Some(socket) = self.ipc_socket_path() {
            cmd.env(spectre_ipc::SOCKET_ENV, socket);
        }
        if let Some(path) = spectre_config::Config::active_path() {
            cmd.env(spectre_config::CONFIG_ENV, path);
        }
        if let Some(display) = self.xdisplay {
            cmd.env("DISPLAY", format!(":{display}"));
        }
        cmd.args(args)
            .env("WAYLAND_DISPLAY", &self.socket_name)
            .env("XDG_SESSION_TYPE", "wayland")
            .env("XDG_CURRENT_DESKTOP", "Spectre")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());

        match crate::with_default_child_signal(|| cmd.spawn()) {
            Ok(child) => {
                let pid = child.id();
                drop(child);
                Some(pid)
            }
            Err(err) => {
                tracing::warn!(?err, ?program, "failed to spawn");
                None
            }
        }
    }

    fn carry_window(&mut self, delta: isize) {
        let count = self.workspaces.count();
        if count == 0 {
            return;
        }
        let target =
            (self.workspaces.active_index() as isize + delta).rem_euclid(count as isize) as usize;
        if let Some(window) = self.focus.clone() {
            self.workspaces.move_window(&window, target);
        }
        self.switch_workspace_relative(delta);
        if let Some(window) = self.workspaces.active().elements().last().cloned() {
            self.focus_window(Some(&window));
        }
    }

    pub fn set_panel_running(&mut self, on: bool) {
        match on {
            true if self.panel.is_none() => self.panel = self.spawn_pid("spectre-panel"),
            false => {
                if let Some(pid) = self.panel.take() {
                    unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
                }
            }
            true => {}
        }
    }

    fn toggle_launcher(&mut self) {
        if let Some(pid) = self.launcher.take() {
            let alive = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
            if alive {
                unsafe { libc::kill(pid as libc::pid_t, libc::SIGTERM) };
                return;
            }
        }
        self.start_xwayland_if_needed();
        self.launcher = self.spawn_pid("spectre-launcher");
    }

    fn show_edge_cursor(&mut self, over_nothing: bool) {
        let mut edges = None;
        if over_nothing {
            if let Some((_, found)) = self.edges_under_pointer() {
                edges = Some(found);
            }
        }
        match edges {
            Some(edges) => {
                self.cursor_status = smithay::input::pointer::CursorImageStatus::Named(resize_icon(edges));
                self.edge_cursor = true;
            }
            None => {
                if self.edge_cursor {
                    self.cursor_status = smithay::input::pointer::CursorImageStatus::default_named();
                    self.edge_cursor = false;
                }
            }
        }
    }

    fn on_pointer_motion<B: InputBackend>(&mut self, event: B::PointerMotionEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let delta = event.delta();
        let location = match self.pointer_is_locked() {
            true => self.pointer_position(),
            false => {
                let wanted = self.clamp_to_outputs(self.pointer_position() + delta);
                self.keep_the_pointer_inside(wanted)
            }
        };
        self.set_pointer_position(location);
        if self.share_pick.is_some() {
            self.mark_dirty();
            return;
        }
        if self.region.is_some() {
            self.region_pointer_moved();
            return;
        }
        if self.overview.is_some() {
            self.overview_pointer_moved();
            return;
        }
        if self.window_menu.is_some() {
            self.menu_pointer_moved();
            return;
        }
        let under = self.surface_under_pointer();
        if !self.is_resizing() {
            self.forget_cursor_of_old_surface(under.as_ref().map(|(surface, _)| surface));
            self.show_edge_cursor(under.is_none());
        }

        let pointer = self.pointer.clone();
        pointer.motion(
            self,
            under.clone(),
            &MotionEvent { location, serial, time: event.time_msec() },
        );
        pointer.relative_motion(
            self,
            under,
            &RelativeMotionEvent {
                delta,
                delta_unaccel: event.delta_unaccel(),
                utime: event.time(),
            },
        );
        pointer.frame(self);
        self.follow_mouse_focus();
        self.watch_hot_corner();
        self.mark_dirty();
    }

    fn on_pointer_motion_absolute<B: InputBackend>(&mut self, event: B::PointerMotionAbsoluteEvent) {
        let Some(output) = self.outputs().first().cloned() else {
            return;
        };
        let Some(geometry) = self.workspaces.output_geometry(&output) else {
            return;
        };

        let serial = SERIAL_COUNTER.next_serial();
        let location = geometry.loc.to_f64() + event.position_transformed(geometry.size);
        self.set_pointer_position(location);
        if self.share_pick.is_some() {
            self.mark_dirty();
            return;
        }
        if self.region.is_some() {
            self.region_pointer_moved();
            return;
        }
        if self.overview.is_some() {
            self.overview_pointer_moved();
            return;
        }
        if self.window_menu.is_some() {
            self.menu_pointer_moved();
            return;
        }
        let under = self.surface_under_pointer();
        if !self.is_resizing() {
            self.forget_cursor_of_old_surface(under.as_ref().map(|(surface, _)| surface));
            self.show_edge_cursor(under.is_none());
        }

        let pointer = self.pointer.clone();
        pointer.motion(self, under, &MotionEvent { location, serial, time: event.time_msec() });
        pointer.frame(self);
        self.follow_mouse_focus();
        self.watch_hot_corner();
        self.mark_dirty();
    }

    fn on_pointer_button<B: InputBackend>(&mut self, event: B::PointerButtonEvent) {
        let serial = SERIAL_COUNTER.next_serial();
        let button = event.button_code();
        let state = event.state();
        let time = event.time_msec();

        if self.share_pick.is_some() {
            self.share_pick_button(button, state);
            return;
        }
        if self.region.is_some() {
            self.region_button(button, state);
            return;
        }
        if self.overview.is_some() {
            self.overview_button(button, state);
            return;
        }
        if self.window_menu.is_some() {
            self.menu_button(state == ButtonState::Pressed);
            return;
        }
        if self.locked() {
            let pointer = self.pointer.clone();
            pointer.button(self, &ButtonEvent { button, state, serial, time });
            pointer.frame(self);
            return;
        }

        if state == ButtonState::Pressed {
            self.logo_armed = false;
            if button == BTN_LEFT {
                if let Some((window, edges)) = self.edges_under_pointer() {
                    self.focus_window(Some(&window));
                    self.start_resize(&window, edges, serial);
                    return;
                }
            }
            if let Some((window, part)) = self.decoration_under_pointer() {
                self.focus_window(Some(&window));
                self.on_decoration_press(&window, part, button, serial, time);
                return;
            }
            if let Some(window) = self.window_under_pointer() {
                if self.focus.as_ref() != Some(&window) {
                    self.focus_window(Some(&window));
                }
            } else if button == BTN_RIGHT && self.surface_under_pointer().is_none() {
                let pointer = self.pointer_position();
                let at = Point::<i32, smithay::utils::Logical>::from((
                    pointer.x.round() as i32,
                    pointer.y.round() as i32,
                ));
                self.open_desktop_menu(at);
                return;
            }
        }

        let pointer = self.pointer.clone();
        pointer.button(self, &ButtonEvent { button, state, serial, time });
        pointer.frame(self);
    }

    fn on_decoration_press(
        &mut self,
        window: &smithay::desktop::Window,
        part: Part,
        button: u32,
        serial: smithay::utils::Serial,
        time: u32,
    ) {
        use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel::State as Top;

        if button == BTN_RIGHT {
            let pointer = self.pointer_position();
            let at = Point::<i32, smithay::utils::Logical>::from((pointer.x.round() as i32, pointer.y.round() as i32));
            self.open_window_menu(window, at);
            return;
        }
        if button != BTN_LEFT {
            return;
        }

        match part {
            Part::Close => self.close_window(window),
            Part::Minimize => self.minimize(window),
            Part::Maximize => {
                let on = self.has_state(window, Top::Maximized);
                self.set_maximized(window, !on);
            }
            Part::Titlebar => {
                if self.is_double_click(window, time) {
                    let on = self.has_state(window, Top::Maximized);
                    self.set_maximized(window, !on);
                    return;
                }
                if self.has_state(window, Top::Maximized) {
                    return;
                }
                self.start_move(window, serial);
            }
            Part::Border => {}
        }
    }

    fn is_double_click(&mut self, window: &smithay::desktop::Window, time: u32) -> bool {
        let same = self.last_click.as_ref().is_some_and(|(w, t)| {
            w == window && time.saturating_sub(*t) <= DOUBLE_CLICK_MS
        });
        self.last_click = if same { None } else { Some((window.clone(), time)) };
        same
    }

    pub fn start_move(&mut self, window: &smithay::desktop::Window, serial: smithay::utils::Serial) {
        let Some(location) = self.workspaces.active().element_location(window) else {
            return;
        };
        let start_data = GrabStartData {
            focus: None,
            button: BTN_LEFT,
            location: self.pointer_position(),
        };
        let grab = MoveGrab::new(start_data, window.clone(), location);
        let pointer = self.pointer.clone();
        pointer.set_grab(self, grab, serial, Focus::Clear);
    }

    fn on_pointer_axis<B: InputBackend>(&mut self, event: B::PointerAxisEvent) {
        if self.overview.is_some() || self.window_menu.is_some() {
            return;
        }
        let mut frame = AxisFrame::new(event.time_msec()).source(event.source());

        for axis in [Axis::Horizontal, Axis::Vertical] {
            if let Some(discrete) = event.amount_v120(axis) {
                frame = frame.v120(axis, discrete as i32);
            }
            match event.amount(axis) {
                Some(amount) => frame = frame.value(axis, amount),
                None if event.source() == AxisSource::Finger => frame = frame.stop(axis),
                None => {}
            }
        }

        let pointer = self.pointer.clone();
        pointer.axis(self, frame);
        pointer.frame(self);
    }

    fn follow_mouse_focus(&mut self) {
        if self.locked() {
            return;
        }
        if !self.config.input.pointer.focus_follows_mouse {
            return;
        }
        if let Some(window) = self.window_under_pointer() {
            if self.focus.as_ref() != Some(&window) {
                self.focus_window(Some(&window));
            }
        }
    }

    fn clamp_to_outputs(&self, mut location: Point<f64, smithay::utils::Logical>) -> Point<f64, smithay::utils::Logical> {
        let outputs = self.outputs();
        if outputs.is_empty() {
            return location;
        }
        if outputs
            .iter()
            .filter_map(|o| self.workspaces.output_geometry(o))
            .any(|g| g.to_f64().contains(location))
        {
            return location;
        }
        if let Some(geometry) = outputs.first().and_then(|o| self.workspaces.output_geometry(o)) {
            let g = geometry.to_f64();
            location.x = location.x.clamp(g.loc.x, g.loc.x + g.size.w - 1.0);
            location.y = location.y.clamp(g.loc.y, g.loc.y + g.size.h - 1.0);
        }
        location
    }
}

pub fn shell_split(input: &str) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;

    for c in input.chars() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), c) => current.push(c),
            (None, '\'') | (None, '"') => {
                quote = Some(c);
                has_token = true;
            }
            (None, c) if c.is_whitespace() => {
                if has_token {
                    out.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            (None, c) => {
                current.push(c);
                has_token = true;
            }
        }
    }

    if quote.is_some() {
        return None;
    }
    if has_token {
        out.push(current);
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_a_plain_command_line() {
        assert_eq!(shell_split("foot -e fish").unwrap(), ["foot", "-e", "fish"]);
    }

    #[test]
    fn collapses_repeated_whitespace() {
        assert_eq!(shell_split("  foot   -e  ").unwrap(), ["foot", "-e"]);
    }

    #[test]
    fn keeps_quoted_arguments_together() {
        assert_eq!(
            shell_split(r#"sh -c "echo hello world""#).unwrap(),
            ["sh", "-c", "echo hello world"]
        );
        assert_eq!(shell_split("echo 'a b'").unwrap(), ["echo", "a b"]);
    }

    #[test]
    fn an_empty_quoted_argument_survives() {
        assert_eq!(shell_split(r#"foo "" bar"#).unwrap(), ["foo", "", "bar"]);
    }

    #[test]
    fn an_unbalanced_quote_is_an_error() {
        assert!(shell_split(r#"foot -e "fish"#).is_none());
    }

    #[test]
    fn an_empty_command_yields_no_arguments() {
        assert_eq!(shell_split("   ").unwrap(), Vec::<String>::new());
    }
}

fn sibling_program(program: &str) -> std::path::PathBuf {
    let plain = std::path::PathBuf::from(program);
    if program.contains('/') || !program.starts_with("spectre") {
        return plain;
    }
    let Ok(compositor) = std::env::current_exe() else {
        return plain;
    };
    let Some(directory) = compositor.parent() else {
        return plain;
    };
    let sibling = directory.join(program);
    if sibling.is_file() {
        return sibling;
    }
    plain
}

#[cfg(test)]
mod sibling_tests {
    use super::sibling_program;
    use std::path::PathBuf;

    #[test]
    fn a_program_of_someone_else_stays_a_plain_name() {
        assert_eq!(sibling_program("konsole"), PathBuf::from("konsole"));
    }

    #[test]
    fn a_path_is_left_alone() {
        let given = "/usr/local/bin/spectre-settings";
        assert_eq!(sibling_program(given), PathBuf::from(given));
    }

    #[test]
    fn a_spectre_program_next_to_the_compositor_wins() {
        let compositor = std::env::current_exe().unwrap();
        let directory = compositor.parent().unwrap();
        let sibling = directory.join("spectre-sibling-test");
        std::fs::write(&sibling, b"#!/bin/sh\n").unwrap();
        assert_eq!(sibling_program("spectre-sibling-test"), sibling);
        std::fs::remove_file(&sibling).unwrap();
    }

    #[test]
    fn without_a_sibling_the_search_path_still_decides() {
        assert_eq!(sibling_program("spectre-not-installed"), PathBuf::from("spectre-not-installed"));
    }
}
