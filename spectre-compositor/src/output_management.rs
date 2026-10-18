use std::sync::{Arc, Mutex};

use smithay::output::Mode;
use smithay::reexports::wayland_protocols_wlr::output_management::v1::server::{
    zwlr_output_configuration_head_v1::{self, ZwlrOutputConfigurationHeadV1},
    zwlr_output_configuration_v1::{self, ZwlrOutputConfigurationV1},
    zwlr_output_head_v1::{self, ZwlrOutputHeadV1},
    zwlr_output_manager_v1::{self, ZwlrOutputManagerV1},
    zwlr_output_mode_v1::{self, ZwlrOutputModeV1},
};
use smithay::reexports::wayland_server::protocol::wl_output::Transform;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};

use crate::state::Spectre;

const VERSION: u32 = 4;

#[derive(Debug, Clone, PartialEq)]
pub struct Head {
    pub name: String,
    pub modes: Vec<Mode>,
    pub current: Option<Mode>,
    pub preferred: Option<Mode>,
    pub position: (i32, i32),
    pub scale: f64,
    pub on: bool,
    pub size_mm: (i32, i32),
    pub make: String,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Wish {
    pub name: String,
    pub on: bool,
    pub mode: Option<Mode>,
    pub position: Option<(i32, i32)>,
    pub scale: Option<f64>,
    pub turned: bool,
}

#[derive(Default)]
pub struct OutputManagement {
    serial: u32,
    managers: Vec<ZwlrOutputManagerV1>,
    shown: Vec<ZwlrOutputHeadV1>,
    last: Vec<Head>,
}

pub struct Configuration {
    serial: u32,
    wishes: Mutex<Vec<Arc<Mutex<Wish>>>>,
}

pub fn make_global(display: &DisplayHandle) {
    display.create_global::<Spectre, ZwlrOutputManagerV1, ()>(VERSION, ());
}

pub fn wishes_into_display(wishes: &[Wish], display: &mut spectre_config::Display) -> bool {
    let mut any_on = false;
    for wish in wishes {
        if wish.on {
            any_on = true;
        }
    }
    if !any_on {
        return false;
    }

    let mut placed: Vec<&Wish> = Vec::new();
    for wish in wishes {
        let screen = display.screen_mut(&wish.name);
        screen.on = Some(wish.on);
        if !wish.on {
            continue;
        }
        if let Some(mode) = wish.mode {
            let hz = (mode.refresh as f64 / 1000.0).round() as u32;
            let refresh = if hz == 0 { None } else { Some(hz) };
            screen.resolution = Some(spectre_config::display::format_mode(mode.size.w, mode.size.h, refresh));
        }
        if let Some(scale) = wish.scale {
            screen.scale = Some(scale);
        }
        if wish.position.is_some() {
            placed.push(wish);
        }
    }

    placed.sort_by_key(|wish| wish.position.unwrap_or_default());
    for (index, wish) in placed.iter().enumerate() {
        display.screen_mut(&wish.name).place = Some(index as u32 + 1);
    }
    true
}

impl Spectre {
    pub fn heads(&self) -> Vec<Head> {
        let mut heads = Vec::new();
        for output in self.outputs() {
            let properties = output.physical_properties();
            let position = output.current_location();
            heads.push(Head {
                name: output.name(),
                modes: output.modes(),
                current: output.current_mode(),
                preferred: output.preferred_mode(),
                position: (position.x, position.y),
                scale: output.current_scale().fractional_scale(),
                on: true,
                size_mm: (properties.size.w, properties.size.h),
                make: properties.make,
                model: properties.model,
            });
        }
        for off in &self.screens_off {
            let mut modes = Vec::new();
            for mode in &off.modes {
                modes.push(Mode {
                    size: (mode.width, mode.height).into(),
                    refresh: mode.refresh as i32 * 1000,
                });
            }
            heads.push(Head {
                name: off.name.clone(),
                modes,
                current: None,
                preferred: None,
                position: (0, 0),
                scale: off.scale,
                on: false,
                size_mm: (0, 0),
                make: String::from("Spectre"),
                model: off.name.clone(),
            });
        }
        heads
    }

    pub fn announce_screens(&mut self) {
        let heads = self.heads();
        if heads == self.output_management.last {
            return;
        }
        self.output_management.last = heads;
        self.output_management.serial += 1;

        for head in std::mem::take(&mut self.output_management.shown) {
            if head.is_alive() {
                head.finished();
            }
        }
        self.output_management.managers.retain(|manager| manager.is_alive());
        let managers = self.output_management.managers.clone();
        for manager in managers {
            self.show_heads(&manager);
        }
    }

    fn show_heads(&mut self, manager: &ZwlrOutputManagerV1) {
        let Some(client) = manager.client() else {
            return;
        };
        let dh = self.display_handle.clone();
        let heads = self.heads();
        for head in &heads {
            let Ok(object) = client.create_resource::<ZwlrOutputHeadV1, _, Spectre>(&dh, manager.version(), head.name.clone())
            else {
                continue;
            };
            manager.head(&object);
            describe_head(&dh, &client, &object, head);
            self.output_management.shown.push(object);
        }
        manager.done(self.output_management.serial);
    }

    fn try_configuration(&mut self, configuration: &ZwlrOutputConfigurationV1, data: &Configuration, really: bool) {
        if data.serial != self.output_management.serial {
            configuration.cancelled();
            return;
        }
        let mut wishes = Vec::new();
        for wish in data.wishes.lock().unwrap().iter() {
            wishes.push(wish.lock().unwrap().clone());
        }
        for wish in &wishes {
            if wish.turned {
                configuration.failed();
                return;
            }
        }
        let mut display = self.config.display.clone();
        if !wishes_into_display(&wishes, &mut display) {
            configuration.failed();
            return;
        }
        if really && display != self.config.display {
            tracing::info!("a program changed the screen settings");
            self.config.display = display;
            self.mark_display_dirty();
        }
        configuration.succeeded();
    }
}

fn describe_head(dh: &DisplayHandle, client: &Client, object: &ZwlrOutputHeadV1, head: &Head) {
    object.name(head.name.clone());
    object.description(format!("{} {}", head.make, head.name));
    if head.size_mm.0 > 0 && head.size_mm.1 > 0 {
        object.physical_size(head.size_mm.0, head.size_mm.1);
    }
    let mut current = None;
    for mode in &head.modes {
        let Ok(mode_object) = client.create_resource::<ZwlrOutputModeV1, _, Spectre>(dh, object.version(), *mode) else {
            continue;
        };
        object.mode(&mode_object);
        mode_object.size(mode.size.w, mode.size.h);
        if mode.refresh > 0 {
            mode_object.refresh(mode.refresh);
        }
        if head.preferred == Some(*mode) {
            mode_object.preferred();
        }
        if head.current == Some(*mode) && current.is_none() {
            current = Some(mode_object);
        }
    }
    object.enabled(head.on as i32);
    if head.on {
        if let Some(mode_object) = current {
            object.current_mode(&mode_object);
        }
        object.position(head.position.0, head.position.1);
        object.transform(Transform::Normal);
        object.scale(head.scale);
    }
    if object.version() >= 2 {
        object.make(head.make.clone());
        object.model(head.model.clone());
    }
    if object.version() >= 4 {
        object.adaptive_sync(zwlr_output_head_v1::AdaptiveSyncState::Disabled);
    }
}

impl GlobalDispatch<ZwlrOutputManagerV1, ()> for Spectre {
    fn bind(
        state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrOutputManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        let manager = data_init.init(resource, ());
        state.show_heads(&manager);
        state.output_management.managers.push(manager);
    }
}

impl Dispatch<ZwlrOutputManagerV1, ()> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        manager: &ZwlrOutputManagerV1,
        request: zwlr_output_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_manager_v1::Request::CreateConfiguration { id, serial } => {
                let configuration = Configuration { serial, wishes: Mutex::new(Vec::new()) };
                data_init.init(id, configuration);
            }
            zwlr_output_manager_v1::Request::Stop => {
                state.output_management.managers.retain(|known| known != manager);
                manager.finished();
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputHeadV1, String> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        head: &ZwlrOutputHeadV1,
        _request: zwlr_output_head_v1::Request,
        _data: &String,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        state.output_management.shown.retain(|known| known != head);
    }
}

impl Dispatch<ZwlrOutputModeV1, Mode> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _mode: &ZwlrOutputModeV1,
        _request: zwlr_output_mode_v1::Request,
        _data: &Mode,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl Dispatch<ZwlrOutputConfigurationV1, Configuration> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        configuration: &ZwlrOutputConfigurationV1,
        request: zwlr_output_configuration_v1::Request,
        data: &Configuration,
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            zwlr_output_configuration_v1::Request::EnableHead { id, head } => {
                let name = head.data::<String>().cloned().unwrap_or_default();
                let wish = Arc::new(Mutex::new(Wish { name, on: true, ..Wish::default() }));
                data.wishes.lock().unwrap().push(wish.clone());
                data_init.init(id, wish);
            }
            zwlr_output_configuration_v1::Request::DisableHead { head } => {
                let name = head.data::<String>().cloned().unwrap_or_default();
                let wish = Arc::new(Mutex::new(Wish { name, on: false, ..Wish::default() }));
                data.wishes.lock().unwrap().push(wish);
            }
            zwlr_output_configuration_v1::Request::Apply => state.try_configuration(configuration, data, true),
            zwlr_output_configuration_v1::Request::Test => state.try_configuration(configuration, data, false),
            _ => {}
        }
    }
}

impl Dispatch<ZwlrOutputConfigurationHeadV1, Arc<Mutex<Wish>>> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _head: &ZwlrOutputConfigurationHeadV1,
        request: zwlr_output_configuration_head_v1::Request,
        data: &Arc<Mutex<Wish>>,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let mut wish = data.lock().unwrap();
        match request {
            zwlr_output_configuration_head_v1::Request::SetMode { mode } => {
                wish.mode = mode.data::<Mode>().copied();
            }
            zwlr_output_configuration_head_v1::Request::SetCustomMode { width, height, refresh } => {
                wish.mode = Some(Mode { size: (width, height).into(), refresh });
            }
            zwlr_output_configuration_head_v1::Request::SetPosition { x, y } => {
                wish.position = Some((x, y));
            }
            zwlr_output_configuration_head_v1::Request::SetScale { scale } => {
                wish.scale = Some(scale);
            }
            zwlr_output_configuration_head_v1::Request::SetTransform { transform } => {
                let normal = matches!(transform.into_result(), Ok(Transform::Normal));
                wish.turned = !normal;
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wish(name: &str, on: bool, x: i32) -> Wish {
        Wish { name: name.to_owned(), on, position: Some((x, 0)), ..Wish::default() }
    }

    #[test]
    fn screens_are_placed_from_left_to_right_by_position() {
        let mut display = spectre_config::Display::default();
        let wishes = [wish("B", true, 1920), wish("A", true, 0)];
        assert!(wishes_into_display(&wishes, &mut display));
        assert_eq!(display.place_of("A"), Some(1));
        assert_eq!(display.place_of("B"), Some(2));
    }

    #[test]
    fn a_mode_and_scale_become_the_screen_settings() {
        let mut display = spectre_config::Display::default();
        let mut only = wish("A", true, 0);
        only.mode = Some(Mode { size: (2560, 1440).into(), refresh: 143_912 });
        only.scale = Some(1.5);
        assert!(wishes_into_display(&[only], &mut display));
        assert_eq!(display.resolution_for("A"), "2560x1440@144");
        assert_eq!(display.scale_for("A"), 1.5);
    }

    #[test]
    fn turning_every_screen_off_is_refused() {
        let mut display = spectre_config::Display::default();
        let wishes = [wish("A", false, 0), wish("B", false, 0)];
        assert!(!wishes_into_display(&wishes, &mut display));
        assert!(display.screens.is_empty());
    }

    #[test]
    fn a_screen_can_be_turned_off_next_to_one_that_stays_on() {
        let mut display = spectre_config::Display::default();
        let wishes = [wish("A", true, 0), wish("B", false, 0)];
        assert!(wishes_into_display(&wishes, &mut display));
        assert!(display.is_on("A"));
        assert!(!display.is_on("B"));
    }
}
