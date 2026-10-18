use std::time::Duration;

use smithay::desktop::{PopupKind, PopupManager};
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::DisplayHandle;
use smithay::utils::{Logical, Rectangle};
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::input_method::{InputMethodHandler, InputMethodManagerState, PopupSurface};
use smithay::wayland::keyboard_shortcuts_inhibit::{
    KeyboardShortcutsInhibitHandler, KeyboardShortcutsInhibitState, KeyboardShortcutsInhibitor,
};
use smithay::wayland::selection::primary_selection::PrimarySelectionState;
use smithay::wayland::selection::{ext_data_control, wlr_data_control};
use smithay::wayland::xdg_activation::{
    XdgActivationHandler, XdgActivationState, XdgActivationToken, XdgActivationTokenData,
};
use smithay::wayland::xdg_foreign::{XdgForeignHandler, XdgForeignState};

use crate::state::Spectre;

const ACTIVATION_TIME: Duration = Duration::from_secs(10);

pub struct Protocols {
    pub activation: XdgActivationState,
    pub foreign: XdgForeignState,
    pub shortcuts_inhibit: KeyboardShortcutsInhibitState,
    pub wlr_data_control: wlr_data_control::DataControlState,
    pub ext_data_control: ext_data_control::DataControlState,
}

impl Protocols {
    pub fn new(dh: &DisplayHandle, primary: &PrimarySelectionState) -> Self {
        smithay::wayland::cursor_shape::CursorShapeManagerState::new::<Spectre>(dh);
        smithay::wayland::single_pixel_buffer::SinglePixelBufferState::new::<Spectre>(dh);
        smithay::wayland::text_input::TextInputManagerState::new::<Spectre>(dh);
        InputMethodManagerState::new::<Spectre, _>(dh, |_| true);
        smithay::wayland::virtual_keyboard::VirtualKeyboardManagerState::new::<Spectre, _>(dh, |_| true);
        Self {
            activation: XdgActivationState::new::<Spectre>(dh),
            foreign: XdgForeignState::new::<Spectre>(dh),
            shortcuts_inhibit: KeyboardShortcutsInhibitState::new::<Spectre>(dh),
            wlr_data_control: wlr_data_control::DataControlState::new::<Spectre, _>(dh, Some(primary), |_| true),
            ext_data_control: ext_data_control::DataControlState::new::<Spectre, _>(dh, Some(primary), |_| true),
        }
    }
}

impl Spectre {
    pub fn bring_to_front(&mut self, surface: &WlSurface) {
        let mut hidden = None;
        for (window, _) in &self.minimized {
            if window.wl_surface().as_deref() == Some(surface) {
                hidden = Some(window.clone());
            }
        }
        if let Some(window) = hidden {
            self.restore(&window);
            return;
        }
        let Some((index, window)) = self.workspaces.find_surface(surface) else {
            return;
        };
        if index != self.workspaces.active_index() {
            self.switch_workspace(index);
        }
        self.focus_window(Some(&window));
    }
}

impl XdgActivationHandler for Spectre {
    fn activation_state(&mut self) -> &mut XdgActivationState {
        &mut self.protocols.activation
    }

    fn request_activation(&mut self, token: XdgActivationToken, token_data: XdgActivationTokenData, surface: WlSurface) {
        let fresh = token_data.timestamp.elapsed() < ACTIVATION_TIME;
        self.protocols.activation.remove_token(&token);
        if !fresh {
            tracing::debug!("a program asked too late to come to the front");
            return;
        }
        self.bring_to_front(&surface);
    }
}

impl XdgForeignHandler for Spectre {
    fn xdg_foreign_state(&mut self) -> &mut XdgForeignState {
        &mut self.protocols.foreign
    }
}

impl KeyboardShortcutsInhibitHandler for Spectre {
    fn keyboard_shortcuts_inhibit_state(&mut self) -> &mut KeyboardShortcutsInhibitState {
        &mut self.protocols.shortcuts_inhibit
    }

    fn new_inhibitor(&mut self, inhibitor: KeyboardShortcutsInhibitor) {
        inhibitor.activate();
    }
}

impl wlr_data_control::DataControlHandler for Spectre {
    fn data_control_state(&self) -> &wlr_data_control::DataControlState {
        &self.protocols.wlr_data_control
    }
}

impl ext_data_control::DataControlHandler for Spectre {
    fn data_control_state(&self) -> &ext_data_control::DataControlState {
        &self.protocols.ext_data_control
    }
}

impl smithay::wayland::tablet_manager::TabletSeatHandler for Spectre {}

impl InputMethodHandler for Spectre {
    fn new_popup(&mut self, surface: PopupSurface) {
        if let Err(err) = self.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!(?err, "could not show the popup of the input method");
        }
    }

    fn dismiss_popup(&mut self, surface: PopupSurface) {
        let Some(parent) = surface.get_parent().map(|parent| parent.surface.clone()) else {
            return;
        };
        let _ = PopupManager::dismiss_popup(&parent, &PopupKind::from(surface));
        self.mark_dirty();
    }

    fn popup_repositioned(&mut self, _surface: PopupSurface) {
        self.mark_dirty();
    }

    fn parent_geometry(&self, parent: &WlSurface) -> Rectangle<i32, Logical> {
        match self.window_for_surface(parent) {
            Some(window) => window.geometry(),
            None => Rectangle::default(),
        }
    }
}

smithay::delegate_xdg_activation!(Spectre);
smithay::delegate_xdg_foreign!(Spectre);
smithay::delegate_keyboard_shortcuts_inhibit!(Spectre);
smithay::delegate_data_control!(Spectre);
smithay::delegate_ext_data_control!(Spectre);
smithay::delegate_cursor_shape!(Spectre);
smithay::delegate_single_pixel_buffer!(Spectre);
smithay::delegate_text_input_manager!(Spectre);
smithay::delegate_input_method_manager!(Spectre);
smithay::delegate_virtual_keyboard_manager!(Spectre);
