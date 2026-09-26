use smithay::delegate_compositor;
use smithay::delegate_data_device;
use smithay::delegate_dmabuf;
use smithay::delegate_layer_shell;
use smithay::delegate_output;
use smithay::delegate_primary_selection;
use smithay::delegate_seat;
use smithay::delegate_shm;
use smithay::delegate_xdg_decoration;
use smithay::delegate_xdg_shell;
use smithay::desktop::{
    find_popup_root_surface, get_popup_toplevel_coords, layer_map_for_output, PopupKind,
    PopupKeyboardGrab, PopupPointerGrab, PopupUngrabStrategy, Window, WindowSurfaceType,
};
use smithay::input::pointer::{CursorImageStatus, Focus};
use smithay::input::{Seat, SeatHandler, SeatState};
use smithay::output::Output;
use smithay::reexports::wayland_protocols::xdg::decoration::zv1::server::zxdg_toplevel_decoration_v1::Mode as DecorationMode;
use smithay::reexports::wayland_protocols::xdg::shell::server::xdg_toplevel;
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_output::WlOutput;
use smithay::reexports::wayland_server::protocol::wl_seat::WlSeat;
use smithay::reexports::wayland_server::protocol::wl_surface::WlSurface;
use smithay::reexports::wayland_server::Client;
use smithay::utils::{Logical, Point, Rectangle, Serial};
use smithay::backend::allocator::dmabuf::Dmabuf;
use smithay::wayland::buffer::BufferHandler;
use smithay::wayland::dmabuf::{DmabufGlobal, DmabufHandler, DmabufState, ImportNotifier};
use smithay::wayland::compositor::{
    get_parent, is_sync_subsurface, with_states, CompositorClientState, CompositorHandler,
    CompositorState,
};
use smithay::wayland::output::OutputHandler;
use smithay::wayland::selection::data_device::{
    set_data_device_focus, ClientDndGrabHandler, DataDeviceHandler, DataDeviceState, ServerDndGrabHandler,
};
use smithay::wayland::selection::primary_selection::{
    set_primary_focus, PrimarySelectionHandler, PrimarySelectionState,
};
use smithay::wayland::selection::{SelectionHandler, SelectionSource, SelectionTarget};
use std::os::unix::io::OwnedFd;
use smithay::wayland::seat::WaylandFocus;
use smithay::wayland::shell::wlr_layer::{
    Layer, LayerSurface as WlrLayerSurface, LayerSurfaceData, WlrLayerShellHandler,
    WlrLayerShellState,
};
use smithay::wayland::shell::xdg::{
    PopupSurface, PositionerState, ToplevelSurface, XdgShellHandler, XdgShellState,
    XdgToplevelSurfaceData,
};
use smithay::wayland::shm::{ShmHandler, ShmState};

use crate::state::{ClientState, Spectre};

impl CompositorHandler for Spectre {
    fn compositor_state(&mut self) -> &mut CompositorState {
        &mut self.compositor_state
    }

    fn client_compositor_state<'a>(&self, client: &'a Client) -> &'a CompositorClientState {
        if let Some(xwayland) = client.get_data::<smithay::xwayland::XWaylandClientData>() {
            return &xwayland.compositor_state;
        }
        &client.get_data::<ClientState>().unwrap().compositor_state
    }

    fn commit(&mut self, surface: &WlSurface) {
        smithay::backend::renderer::utils::on_commit_buffer_handler::<Self>(surface);

        if !is_sync_subsurface(surface) {
            let mut root = surface.clone();
            while let Some(parent) = get_parent(&root) {
                root = parent;
            }
            let window = self
                .pending_windows
                .iter()
                .find(|w| w.wl_surface().as_deref() == Some(&root))
                .cloned()
                .or_else(|| self.window_for_surface(&root));
            if let Some(window) = window {
                window.on_commit();
                self.follow_resize(&window);
            }
        }

        self.popups.commit(surface);
        self.configure_new_popup(surface);
        self.ensure_initial_configure(surface);
        self.start_launcher_slide(surface);
        self.map_new_window(surface);

        self.update_layer_focus();
        self.mark_dirty();
    }
}

impl BufferHandler for Spectre {
    fn buffer_destroyed(&mut self, _buffer: &WlBuffer) {}
}

impl ShmHandler for Spectre {
    fn shm_state(&self) -> &ShmState {
        &self.shm_state
    }
}

impl OutputHandler for Spectre {}

impl DmabufHandler for Spectre {
    fn dmabuf_state(&mut self) -> &mut DmabufState {
        &mut self.dmabuf_state
    }

    fn dmabuf_imported(&mut self, _global: &DmabufGlobal, dmabuf: Dmabuf, notifier: ImportNotifier) {
        self.pending_dmabufs.push((dmabuf, notifier));
        self.mark_dirty();
    }
}

delegate_dmabuf!(Spectre);

delegate_compositor!(Spectre);
delegate_shm!(Spectre);
delegate_output!(Spectre);

impl XdgShellHandler for Spectre {
    fn xdg_shell_state(&mut self) -> &mut XdgShellState {
        &mut self.xdg_shell_state
    }

    fn new_toplevel(&mut self, surface: ToplevelSurface) {
        surface.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        surface.send_configure();

        let window = Window::new_wayland_window(surface);
        self.pending_windows.push(window);
    }

    fn new_popup(&mut self, surface: PopupSurface, _positioner: PositionerState) {
        self.unconstrain_popup(&surface);
        if let Err(err) = self.popups.track_popup(PopupKind::from(surface)) {
            tracing::warn!(?err, "failed to track popup");
        }
    }

    fn popup_destroyed(&mut self, _surface: PopupSurface) {
        self.mark_dirty();
    }

    fn reposition_request(
        &mut self,
        surface: PopupSurface,
        positioner: PositionerState,
        token: u32,
    ) {
        surface.with_pending_state(|state| {
            state.geometry = positioner.get_geometry();
            state.positioner = positioner;
        });
        self.unconstrain_popup(&surface);
        surface.send_repositioned(token);
    }

    fn grab(&mut self, surface: PopupSurface, seat: WlSeat, serial: Serial) {
        let seat: Seat<Self> = Seat::from_resource(&seat).unwrap();
        let kind = PopupKind::Xdg(surface);
        let Some(root) = find_popup_root_surface(&kind).ok() else {
            return;
        };

        let grab = self.popups.grab_popup(root, kind, &seat, serial);
        let Ok(mut grab) = grab else {
            return;
        };

        if let Some(keyboard) = seat.get_keyboard() {
            if keyboard.is_grabbed()
                && !(keyboard.has_grab(serial)
                    || keyboard.has_grab(grab.previous_serial().unwrap_or(serial)))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            keyboard.set_focus(self, grab.current_grab(), serial);
            keyboard.set_grab(self, PopupKeyboardGrab::new(&grab), serial);
        }

        if let Some(pointer) = seat.get_pointer() {
            if pointer.is_grabbed()
                && !(pointer.has_grab(serial)
                    || pointer.has_grab(grab.previous_serial().unwrap_or_else(|| grab.serial())))
            {
                grab.ungrab(PopupUngrabStrategy::All);
                return;
            }
            pointer.set_grab(self, PopupPointerGrab::new(&grab), serial, Focus::Keep);
        }
    }

    fn toplevel_destroyed(&mut self, surface: ToplevelSurface) {
        let window = self
            .workspaces
            .windows()
            .find(|w| w.toplevel().map(|t| t == &surface).unwrap_or(false))
            .cloned();

        if let Some(window) = window {
            self.unmap_window(&window);
        }
        self.pending_windows.retain(|w| w.toplevel() != Some(&surface));
    }

    fn fullscreen_request(&mut self, surface: ToplevelSurface, _output: Option<WlOutput>) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.set_fullscreen(&window, true);
        }
    }

    fn unfullscreen_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.set_fullscreen(&window, false);
        }
    }

    fn maximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.set_maximized(&window, true);
        }
    }

    fn unmaximize_request(&mut self, surface: ToplevelSurface) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.set_maximized(&window, false);
        }
    }

    fn move_request(&mut self, surface: ToplevelSurface, _seat: WlSeat, serial: Serial) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.start_move(&window, serial);
        }
    }

    fn resize_request(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        serial: Serial,
        edges: xdg_toplevel::ResizeEdge,
    ) {
        if let Some(window) = self.window_for_toplevel(&surface) {
            self.start_resize(&window, edges_from_xdg(edges), serial);
        }
    }

    fn show_window_menu(
        &mut self,
        surface: ToplevelSurface,
        _seat: WlSeat,
        _serial: Serial,
        location: Point<i32, Logical>,
    ) {
        let Some(window) = self.window_for_toplevel(&surface) else {
            return;
        };
        let Some(origin) = self.workspaces.active().element_location(&window) else {
            return;
        };
        self.open_window_menu(&window, origin + location);
    }
}

impl smithay::wayland::shell::xdg::decoration::XdgDecorationHandler for Spectre {
    fn new_decoration(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_configure();
    }

    fn request_mode(&mut self, toplevel: ToplevelSurface, mode: DecorationMode) {
        toplevel.with_pending_state(|state| state.decoration_mode = Some(mode));
        toplevel.send_pending_configure();
    }

    fn unset_mode(&mut self, toplevel: ToplevelSurface) {
        toplevel.with_pending_state(|state| {
            state.decoration_mode = Some(DecorationMode::ServerSide);
        });
        toplevel.send_pending_configure();
    }
}

delegate_xdg_shell!(Spectre);
delegate_xdg_decoration!(Spectre);

fn edges_from_xdg(edge: xdg_toplevel::ResizeEdge) -> crate::render::Edges {
    use xdg_toplevel::ResizeEdge;
    let mut edges = crate::render::Edges::default();
    match edge {
        ResizeEdge::Top => edges.top = true,
        ResizeEdge::Bottom => edges.bottom = true,
        ResizeEdge::Left => edges.left = true,
        ResizeEdge::Right => edges.right = true,
        ResizeEdge::TopLeft => {
            edges.top = true;
            edges.left = true;
        }
        ResizeEdge::TopRight => {
            edges.top = true;
            edges.right = true;
        }
        ResizeEdge::BottomLeft => {
            edges.bottom = true;
            edges.left = true;
        }
        ResizeEdge::BottomRight => {
            edges.bottom = true;
            edges.right = true;
        }
        _ => {}
    }
    edges
}

impl WlrLayerShellHandler for Spectre {
    fn shell_state(&mut self) -> &mut WlrLayerShellState {
        &mut self.layer_shell_state
    }

    fn new_layer_surface(
        &mut self,
        surface: WlrLayerSurface,
        wl_output: Option<WlOutput>,
        _layer: Layer,
        namespace: String,
    ) {
        let output = wl_output
            .as_ref()
            .and_then(Output::from_resource)
            .or_else(|| self.outputs().first().cloned());

        let Some(output) = output else {
            tracing::warn!(%namespace, "layer surface requested with no output available");
            return;
        };

        let layer = smithay::desktop::LayerSurface::new(surface, namespace.clone());
        let mut map = layer_map_for_output(&output);
        if let Err(err) = map.map_layer(&layer) {
            tracing::warn!(?err, %namespace, "failed to map layer surface");
        }
    }

    fn new_popup(&mut self, _parent: WlrLayerSurface, popup: PopupSurface) {
        self.unconstrain_popup(&popup);
    }

    fn layer_destroyed(&mut self, surface: WlrLayerSurface) {
        let mut found = None;
        let mut is_launcher = false;
        for output in self.outputs() {
            let mut map = layer_map_for_output(&output);
            let Some(layer) = map.layers().find(|l| l.layer_surface() == &surface).cloned() else {
                continue;
            };
            if layer.namespace() == crate::render::LAUNCHER_NAMESPACE {
                is_launcher = true;
            }
            map.unmap_layer(&layer);
            drop(map);
            found = Some(output);
            break;
        }

        let Some(output) = found else {
            return;
        };
        if is_launcher {
            self.start_launcher_close(output.clone());
        }
        self.reflow_output(&output);
        self.update_layer_focus();
    }
}

delegate_layer_shell!(Spectre);

impl SeatHandler for Spectre {
    type KeyboardFocus = WlSurface;
    type PointerFocus = WlSurface;
    type TouchFocus = WlSurface;

    fn seat_state(&mut self) -> &mut SeatState<Self> {
        &mut self.seat_state
    }

    fn focus_changed(&mut self, seat: &Seat<Self>, focused: Option<&WlSurface>) {
        let dh = self.display_handle.clone();
        let mut client = None;
        if let Some(surface) = focused {
            client = dh.get_client(smithay::reexports::wayland_server::Resource::id(surface)).ok();
        }
        set_data_device_focus(&dh, seat, client.clone());
        set_primary_focus(&dh, seat, client);

        let Some(surface) = focused else {
            if self.focus.is_some() {
                self.focus = None;
                self.mark_dirty();
            }
            return;
        };
        let Some(window) = self.window_for_surface(surface) else {
            return;
        };
        if self.focus.as_ref() != Some(&window) {
            self.focus = Some(window);
            self.mark_dirty();
        }
    }

    fn cursor_image(&mut self, _seat: &Seat<Self>, image: CursorImageStatus) {
        self.cursor_status = image;
        self.mark_dirty();
    }
}

impl SelectionHandler for Spectre {
    type SelectionUserData = ();

    fn new_selection(&mut self, ty: SelectionTarget, source: Option<SelectionSource>, _seat: Seat<Self>) {
        let Some(xwm) = self.xwm.as_mut() else {
            return;
        };
        let mut mime_types = None;
        if let Some(source) = source {
            mime_types = Some(source.mime_types());
        }
        if let Err(err) = xwm.new_selection(ty, mime_types) {
            tracing::warn!(?err, "could not offer the clipboard to X11 programs");
        }
    }

    fn send_selection(
        &mut self,
        ty: SelectionTarget,
        mime_type: String,
        fd: OwnedFd,
        _seat: Seat<Self>,
        _user_data: &(),
    ) {
        if ty == SelectionTarget::Clipboard && mime_type == "image/png" {
            if let Some(image) = self.clipboard_image.clone() {
                std::thread::spawn(move || {
                    let mut pipe = std::fs::File::from(fd);
                    if let Err(err) = std::io::Write::write_all(&mut pipe, &image) {
                        tracing::debug!(?err, "nobody read the picture from the clipboard");
                    }
                });
                return;
            }
        }
        let loop_handle = self.loop_handle.clone();
        let Some(xwm) = self.xwm.as_mut() else {
            return;
        };
        if let Err(err) = xwm.send_selection(ty, mime_type, fd, loop_handle) {
            tracing::warn!(?err, "could not read the clipboard of an X11 program");
        }
    }
}

impl DataDeviceHandler for Spectre {
    fn data_device_state(&self) -> &DataDeviceState {
        &self.data_device_state
    }
}

impl ClientDndGrabHandler for Spectre {}
impl ServerDndGrabHandler for Spectre {}

impl PrimarySelectionHandler for Spectre {
    fn primary_selection_state(&self) -> &PrimarySelectionState {
        &self.primary_selection_state
    }
}

delegate_seat!(Spectre);
delegate_data_device!(Spectre);
delegate_primary_selection!(Spectre);

impl Spectre {
    pub fn window_for_toplevel(&self, toplevel: &ToplevelSurface) -> Option<Window> {
        self.workspaces
            .windows()
            .find(|w| w.toplevel().map(|t| t == toplevel).unwrap_or(false))
            .cloned()
    }

    fn ensure_initial_configure(&mut self, surface: &WlSurface) {
        if let Some(window) = self
            .pending_windows
            .iter()
            .chain(self.workspaces.windows())
            .find(|w| w.wl_surface().as_deref() == Some(surface))
            .cloned()
        {
            if let Some(toplevel) = window.toplevel() {
                let configured = with_states(surface, |states| {
                    states
                        .data_map
                        .get::<XdgToplevelSurfaceData>()
                        .map(|d| d.lock().unwrap().initial_configure_sent)
                        .unwrap_or(true)
                });
                if !configured {
                    toplevel.send_configure();
                }
            }
        }

        for output in self.outputs() {
            let mut map = layer_map_for_output(&output);
            if map.layer_for_surface(surface, WindowSurfaceType::TOPLEVEL).is_none() {
                continue;
            }
            map.arrange();
            let configured = map
                .layer_for_surface(surface, WindowSurfaceType::TOPLEVEL)
                .and_then(|layer| layer.layer_surface().send_pending_configure())
                .is_some();
            drop(map);
            if configured || !initial_configure_sent(surface) {
                self.reflow_output(&output);
            }
            break;
        }
    }

    pub fn map_new_window(&mut self, surface: &WlSurface) {
        let Some(index) = self
            .pending_windows
            .iter()
            .position(|w| w.wl_surface().as_deref() == Some(surface))
        else {
            return;
        };

        if self.pending_windows[index].geometry().size.is_empty() {
            return;
        }

        let window = self.pending_windows.remove(index);
        self.place_window(window);
    }

    fn configure_new_popup(&mut self, surface: &WlSurface) {
        let Some(PopupKind::Xdg(popup)) = self.popups.find_popup(surface) else {
            return;
        };
        if popup.is_initial_configure_sent() {
            return;
        }
        if let Err(err) = popup.send_configure() {
            tracing::warn!(?err, "could not configure a popup");
        }
    }

    fn unconstrain_popup(&self, popup: &PopupSurface) {
        let Ok(root) = find_popup_root_surface(&PopupKind::Xdg(popup.clone())) else {
            return;
        };
        let Some(window) = self.window_for_surface(&root) else {
            self.keep_layer_popup_on_screen(&root, popup);
            return;
        };
        let Some(output) = self.workspaces.active().outputs().next().cloned() else {
            return;
        };
        let Some(output_geo) = self.workspaces.output_geometry(&output) else {
            return;
        };
        let Some(window_loc) = self.workspaces.active().element_location(&window) else {
            return;
        };

        let mut target = output_geo;
        target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
        target.loc -= window_loc;

        popup.with_pending_state(|state| {
            state.geometry = state.positioner.get_unconstrained_geometry(target);
        });
    }
}

impl Spectre {
    fn keep_layer_popup_on_screen(&self, root: &WlSurface, popup: &PopupSurface) {
        for output in self.outputs() {
            let map = layer_map_for_output(&output);
            let Some(layer) = map.layer_for_surface(root, WindowSurfaceType::TOPLEVEL) else {
                continue;
            };
            let Some(place) = map.layer_geometry(layer) else {
                return;
            };
            let Some(screen) = self.workspaces.output_geometry(&output) else {
                return;
            };
            let mut target = Rectangle::from_size(screen.size);
            target.loc -= place.loc;
            target.loc -= get_popup_toplevel_coords(&PopupKind::Xdg(popup.clone()));
            popup.with_pending_state(|state| {
                state.geometry = state.positioner.get_unconstrained_geometry(target);
            });
            return;
        }
    }
}

fn initial_configure_sent(surface: &WlSurface) -> bool {
    with_states(surface, |states| {
        states
            .data_map
            .get::<LayerSurfaceData>()
            .map(|data| data.lock().unwrap().initial_configure_sent)
            .unwrap_or(true)
    })
}
