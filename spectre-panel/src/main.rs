mod clock;
mod draw;
mod icons;
mod layout;
mod menu;
mod readout;
mod tray;

use std::io::{ErrorKind, Read};
use std::time::{Duration, Instant};

const IDLE_INTERVAL: Duration = Duration::from_secs(1);

const READOUT_INTERVAL: Duration = Duration::from_secs(2);

use anyhow::Context;
use smithay_client_toolkit::compositor::{CompositorHandler, CompositorState};
use smithay_client_toolkit::output::{OutputHandler, OutputState};
use smithay_client_toolkit::reexports::calloop::generic::Generic;
use smithay_client_toolkit::reexports::calloop::timer::{TimeoutAction, Timer};
use smithay_client_toolkit::reexports::calloop::{EventLoop, Interest, Mode, PostAction};
use smithay_client_toolkit::reexports::calloop_wayland_source::WaylandSource;
use smithay_client_toolkit::registry::{ProvidesRegistryState, RegistryState};
use smithay_client_toolkit::seat::keyboard::{
    KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers,
};
use smithay_client_toolkit::seat::pointer::{PointerEvent, PointerEventKind, PointerHandler};
use smithay_client_toolkit::seat::{Capability, SeatHandler, SeatState};
use smithay_client_toolkit::shell::wlr_layer::{
    Anchor, KeyboardInteractivity, Layer, LayerShell, LayerShellHandler, LayerSurface,
    LayerSurfaceConfigure,
};
use smithay_client_toolkit::shell::xdg::popup::{Popup, PopupConfigure, PopupHandler};
use smithay_client_toolkit::shell::xdg::window::{Window, WindowConfigure, WindowHandler};
use smithay_client_toolkit::shell::xdg::{XdgPositioner, XdgShell};
use smithay_client_toolkit::shell::WaylandSurface;
use smithay_client_toolkit::reexports::protocols::xdg::shell::client::xdg_positioner;
use smithay_client_toolkit::shm::slot::SlotPool;
use smithay_client_toolkit::shm::{Shm, ShmHandler};
use smithay_client_toolkit::{delegate_registry, registry_handlers};
use spectre_config::{Config, PanelPosition};
use spectre_ipc::{Client, Desktop, Event, Request};
use spectre_text::{Label, TextRenderer};
use wayland_client::globals::registry_queue_init;
use wayland_client::protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface};
use wayland_client::{Connection, QueueHandle};

use spectre_draw::{Canvas, Rect};
use crate::clock::Clock;
use crate::layout::{Item, Placed};
use crate::readout::{system_monitor, Readout};

use smithay_client_toolkit::reexports::client as wayland_client;

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

fn main() -> anyhow::Result<()> {
    init_tracing();

    let (config, error) = Config::load_active();
    if let Some(error) = error {
        tracing::error!(%error, "using built-in defaults");
    }
    let config = config.resolved();
    if !config.panel.enabled {
        tracing::info!("the panel is disabled in the configuration");
        return Ok(());
    }

    let conn = Connection::connect_to_env().context("no Wayland compositor to connect to")?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();

    let compositor = CompositorState::bind(&globals, &qh).context("wl_compositor is missing")?;
    let layer_shell = LayerShell::bind(&globals, &qh)
        .context("this compositor does not support wlr-layer-shell")?;
    let shm = Shm::bind(&globals, &qh).context("wl_shm is missing")?;

    let xdg_shell = XdgShell::bind(&globals, &qh).context("xdg-shell is missing")?;

    let height = config.theme.metrics.panel_height.max(8) as i32;
    let pool = SlotPool::new((1920 * height * 4) as usize, &shm)
        .context("could not allocate the panel's shared memory")?;

    let mut event_loop: EventLoop<Panel> = EventLoop::try_new()?;
    let ipc = connect_ipc(&event_loop);

    let mut panel = Panel {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        compositor,
        layer_shell,
        xdg_shell,
        queue: qh.clone(),
        shm,
        pool,
        bars: Vec::new(),
        pointer: None,
        keyboard: None,
        seat: None,
        exit: false,
        text: TextRenderer::new(),
        config,
        desktop: Desktop::default(),
        status: layout::Status::default(),
        tray_items: Vec::new(),
        tray: None,
        menu_wish: None,
        menu: None,
        session_menu: None,
        dumped: false,
        clock: Clock::now(),
        readout: Readout::new(),
        spawned: Vec::new(),
        ipc,
        started: Instant::now(),
    };

    WaylandSource::new(conn, event_queue).insert(event_loop.handle())?;

    let (tray_sender, tray_receiver) = smithay_client_toolkit::reexports::calloop::channel::channel();
    panel.tray = tray::start(tray_sender);
    if panel.tray.is_none() {
        tracing::info!("running without a system tray");
    }
    event_loop
        .handle()
        .insert_source(tray_receiver, |event, _, panel: &mut Panel| {
            let smithay_client_toolkit::reexports::calloop::channel::Event::Msg(update) = event else {
                return;
            };
            match update {
                tray::Update::Items(items) => {
                    panel.status.tray = items.len();
                    panel.tray_items = items;
                    panel.mark_all();
                    panel.redraw_if_needed();
                }
                tray::Update::Menu { service, menu, entries } => {
                    panel.menu_arrived(service, menu, entries);
                }
            }
        })
        .map_err(|err| anyhow::anyhow!("could not listen to the system tray: {err}"))?;

    event_loop
        .handle()
        .insert_source(Timer::from_duration(Duration::from_secs(1)), |_, _, panel: &mut Panel| {
            panel.tick();
            TimeoutAction::ToDuration(Duration::from_secs(1))
        })
        .map_err(|err| anyhow::anyhow!("could not start the panel clock: {err}"))?;

    event_loop
        .handle()
        .insert_source(Timer::from_duration(READOUT_INTERVAL), |_, _, panel: &mut Panel| {
            panel.sample();
            TimeoutAction::ToDuration(READOUT_INTERVAL)
        })
        .map_err(|err| anyhow::anyhow!("could not start the load readout: {err}"))?;

    event_loop
        .handle()
        .insert_source(Timer::immediate(), |_, _, panel: &mut Panel| {
            if panel.nothing_to_draw() {
                return TimeoutAction::ToDuration(IDLE_INTERVAL);
            }
            let pattern = panel.config.theme.panel_pattern;
            let scale = panel.bars.first().map(|bar| bar.scale).unwrap_or(1);
            match panel.config.effects.pattern_interval(&pattern, scale as f32) {
                Some(interval) => {
                    panel.mark_all();
                    panel.redraw_if_needed();
                    TimeoutAction::ToDuration(interval)
                }
                None => TimeoutAction::ToDuration(IDLE_INTERVAL),
            }
        })
        .map_err(|err| anyhow::anyhow!("could not start the panel animation: {err}"))?;

    tracing::info!("Spectre panel ready");
    event_loop.run(None, &mut panel, |panel| {
        if panel.exit {
            panel.loop_stop();
        }
    })?;
    Ok(())
}

fn init_tracing() {
    use tracing_subscriber::EnvFilter;
    let filter = EnvFilter::try_from_env("SPECTRE_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info"));
    tracing_subscriber::fmt().with_env_filter(filter).with_writer(std::io::stderr).init();
}

fn configure_layer(layer: &LayerSurface, config: &Config, height: i32) {
    let (anchor, size) = match config.panel.position {
        PanelPosition::Top => (Anchor::TOP | Anchor::LEFT | Anchor::RIGHT, (0, height as u32)),
        PanelPosition::Bottom => {
            (Anchor::BOTTOM | Anchor::LEFT | Anchor::RIGHT, (0, height as u32))
        }
        PanelPosition::Left => (Anchor::LEFT | Anchor::TOP | Anchor::BOTTOM, (height as u32, 0)),
        PanelPosition::Right => (Anchor::RIGHT | Anchor::TOP | Anchor::BOTTOM, (height as u32, 0)),
    };
    layer.set_anchor(anchor);
    layer.set_size(size.0, size.1);
    layer.set_exclusive_zone(height);
    layer.set_keyboard_interactivity(KeyboardInteractivity::None);
}

fn connect_ipc(event_loop: &EventLoop<'static, Panel>) -> Option<Client> {
    let mut client = match Client::connect() {
        Ok(client) => client,
        Err(err) => {
            tracing::warn!(%err, "no control socket; the panel will show no windows");
            return None;
        }
    };
    if let Err(err) = client.send(&Request::Subscribe) {
        tracing::warn!(%err, "could not subscribe to desktop state");
        return None;
    }

    let Ok(socket) = client.as_raw().try_clone() else {
        tracing::warn!("could not watch the control socket");
        return Some(client);
    };
    if socket.set_nonblocking(true).is_err() {
        tracing::warn!("could not put the control socket in non-blocking mode");
        return Some(client);
    }

    let inserted = event_loop.handle().insert_source(
        Generic::new(socket, Interest::READ, Mode::Level),
        |_, socket, panel: &mut Panel| {
            panel.read_ipc(&mut &**socket);
            Ok(PostAction::Continue)
        },
    );
    if let Err(err) = inserted {
        tracing::warn!(?err, "could not watch the control socket");
    }
    Some(client)
}

struct Bar {
    output: wl_output::WlOutput,
    name: String,
    layer: LayerSurface,
    width: i32,
    height: i32,
    scale: i32,
    configured: bool,
    dirty: bool,
    canvas: Canvas,
    mask: spectre_draw::PatternMask,
    items: Vec<Placed>,
    pointer_position: Option<(i32, i32)>,
}

struct MenuWish {
    service: String,
    menu: String,
    output: wl_output::WlOutput,
    anchor: Rect,
    serial: u32,
}

struct MenuLevel {
    popup: Popup,
    rows: Vec<menu::Entry>,
    width: i32,
    height: i32,
    scale: i32,
    hovered: Option<usize>,
    opened_row: Option<usize>,
    configured: bool,
    canvas: Canvas,
}

enum Source {
    Tray { service: String, menu: String },
    Session,
}

struct OpenMenu {
    source: Source,
    levels: Vec<MenuLevel>,
}

struct Panel {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    compositor: CompositorState,
    layer_shell: LayerShell,
    xdg_shell: XdgShell,
    queue: QueueHandle<Panel>,
    shm: Shm,
    pool: SlotPool,
    bars: Vec<Bar>,
    pointer: Option<wl_pointer::WlPointer>,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    seat: Option<wl_seat::WlSeat>,
    exit: bool,

    text: TextRenderer,
    config: Config,

    desktop: Desktop,
    status: layout::Status,
    tray_items: Vec<tray::Item>,
    tray: Option<std::sync::mpsc::Sender<tray::Command>>,
    menu_wish: Option<MenuWish>,
    menu: Option<OpenMenu>,
    session_menu: Option<Vec<menu::Entry>>,
    dumped: bool,
    clock: Clock,
    readout: Readout,
    ipc: Option<Client>,
    started: Instant,
    spawned: Vec<std::process::Child>,
}

impl Panel {
    fn loop_stop(&self) {}

    fn mark_all(&mut self) {
        for bar in &mut self.bars {
            bar.dirty = true;
        }
    }

    fn bar_for_surface(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        self.bars.iter().position(|bar| bar.layer.wl_surface() == surface)
    }

    fn add_bar(&mut self, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let name = self.output_name(&output);
        tracing::info!(%name, "putting a panel on this screen");
        let height = self.config.theme.metrics.panel_height.max(8) as i32;
        let surface = self.compositor.create_surface(qh);
        let layer = self.layer_shell.create_layer_surface(
            qh,
            surface,
            Layer::Top,
            Some("spectre-panel"),
            Some(&output),
        );
        configure_layer(&layer, &self.config, height);
        layer.commit();
        self.bars.push(Bar {
            output,
            name,
            layer,
            width: 0,
            height,
            scale: 1,
            configured: false,
            dirty: true,
            canvas: Canvas::new(0, 0),
            mask: spectre_draw::PatternMask::new(),
            items: Vec::new(),
            pointer_position: None,
        });
    }

    fn output_name(&self, output: &wl_output::WlOutput) -> String {
        self.output_state
            .info(output)
            .and_then(|info| info.name)
            .unwrap_or_default()
    }

    fn tick(&mut self) {
        let clock = Clock::now();
        if clock != self.clock {
            self.clock = clock;
            self.mark_all();
        }
        self.spawned.retain_mut(|child| !matches!(child.try_wait(), Ok(Some(_))));
        self.redraw_if_needed();
    }

    fn sample(&mut self) {
        let mut changed = self.readout.refresh();
        let status = layout::Status {
            sound: spectre_status::Sound::read(),
            battery: spectre_status::Battery::read(),
            tray: self.tray_items.len(),
        };
        if status != self.status {
            self.status = status;
            changed = true;
        }
        if changed {
            self.mark_all();
            self.redraw_if_needed();
        }
    }

    fn open_system_monitor(&mut self) {
        let Some(command) = system_monitor() else {
            tracing::warn!("no system monitor found on this machine");
            return;
        };
        let mut words = command.split_whitespace();
        let Some(program) = words.next() else {
            return;
        };
        let result = std::process::Command::new(program)
            .args(words)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match result {
            Ok(child) => {
                tracing::info!(%command, "opened the system monitor");
                self.spawned.push(child);
            }
            Err(err) => tracing::warn!(?err, %command, "could not open the system monitor"),
        }
    }

    fn read_ipc(&mut self, socket: &mut impl Read) {
        let mut buf = [0u8; 8192];
        let mut pending = String::new();
        loop {
            match socket.read(&mut buf) {
                Ok(0) => {
                    tracing::info!("the compositor closed the control socket");
                    self.exit = true;
                    break;
                }
                Ok(n) => pending.push_str(&String::from_utf8_lossy(&buf[..n])),
                Err(err) if err.kind() == ErrorKind::WouldBlock => break,
                Err(err) if err.kind() == ErrorKind::Interrupted => continue,
                Err(err) => {
                    tracing::warn!(?err, "control socket read failed");
                    self.exit = true;
                    break;
                }
            }
        }

        for line in pending.lines().filter(|l| !l.trim().is_empty()) {
            match spectre_ipc::parse_line::<Event>(line) {
                Ok(Event::State(desktop)) => {
                    if desktop != self.desktop {
                        self.desktop = desktop;
                        self.mark_all();
                    }
                }
                Ok(Event::ConfigChanged) => {
                    let (config, error) = spectre_config::Config::load_active();
                    if let Some(error) = error {
                        tracing::warn!(%error, "keeping the running configuration");
                    } else {
                        let moved = self.config.panel.position != config.panel.position
                            || self.config.theme.metrics.panel_height
                                != config.theme.metrics.panel_height;
                        self.config = config;
                        if moved {
                            let height = self.config.theme.metrics.panel_height as i32;
                            for bar in &self.bars {
                                configure_layer(&bar.layer, &self.config, height);
                                bar.layer.commit();
                            }
                        }
                        self.mark_all();
                    }
                }
                Ok(Event::Error { message }) => tracing::warn!(%message, "compositor reported"),
                Ok(Event::Picked { .. }) => {}
                Err(err) => tracing::debug!(%err, "ignoring an unreadable event"),
            }
        }
        self.redraw_if_needed();
    }

    fn send(&mut self, request: Request) {
        if let Some(client) = self.ipc.as_mut() {
            if let Err(err) = client.send(&request) {
                tracing::warn!(?err, "could not send a request");
            }
        }
    }

    fn click(&mut self, bar: usize, x: i32, y: i32, serial: u32) {
        let Some(placed) = layout::item_at(&self.bars[bar].items, x, y) else {
            return;
        };
        let rect = placed.rect;
        match placed.item.clone() {
            Item::Workspace { index, .. } => self.send(Request::SwitchWorkspace { index }),
            Item::Task { id, focused, minimized, .. } => {
                if focused && !minimized {
                    self.send(Request::MinimizeWindow { id });
                } else {
                    self.send(Request::ActivateWindow { id });
                }
            }
            Item::Session => {
                let scale = self.bars[bar].scale.max(1);
                let anchor = Rect::new(rect.x / scale, rect.y / scale, rect.w / scale, rect.h / scale);
                let output = self.bars[bar].output.clone();
                let entries = self.session_entries();
                self.open_menu(output, anchor, serial, entries, Source::Session);
            }
            Item::Launcher => self.send(Request::ToggleLauncher),
            Item::Resources => self.open_system_monitor(),
            Item::Sound { .. } => {
                let scale = self.bars[bar].scale;
                self.touch_the_sound(rect, x, scale);
            }
            Item::Battery { .. } => {}
            Item::Tray { index } => {
                let is_menu = self.tray_items.get(index).is_some_and(|item| item.is_menu);
                self.poke_the_tray(bar, index, rect, is_menu, serial);
            }
            Item::Clock => {}
        }
    }

    fn scroll_over(&mut self, bar: usize, x: i32, y: i32, steps: i32) {
        let Some(placed) = layout::item_at(&self.bars[bar].items, x, y) else {
            return;
        };
        if !matches!(placed.item, Item::Sound { .. }) {
            return;
        }
        spectre_status::Sound::change(steps * -5);
        self.sample();
    }

    fn poke_the_tray(&mut self, bar: usize, index: usize, rect: Rect, menu: bool, serial: u32) {
        let Some(item) = self.tray_items.get(index) else {
            return;
        };
        let Some(orders) = self.tray.as_ref() else {
            return;
        };
        let service = item.service.clone();
        let path = item.path.clone();
        let at = self.bars[bar].pointer_position.unwrap_or((0, 0));

        let order = match (menu, item.menu.clone()) {
            (false, _) => tray::Command::Activate { service, path, at },
            (true, None) => tray::Command::Context { service, path, at },
            (true, Some(menu)) => {
                let scale = self.bars[bar].scale.max(1);
                let anchor = Rect::new(rect.x / scale, rect.y / scale, rect.w / scale, rect.h / scale);
                self.menu_wish = Some(MenuWish {
                    service: service.clone(),
                    menu: menu.clone(),
                    output: self.bars[bar].output.clone(),
                    anchor,
                    serial,
                });
                tray::Command::OpenMenu { service, menu }
            }
        };
        if orders.send(order).is_err() {
            tracing::warn!("the tray gave up");
            self.tray = None;
        }
    }

    fn right_click(&mut self, bar: usize, x: i32, y: i32, serial: u32) {
        let Some(placed) = layout::item_at(&self.bars[bar].items, x, y) else {
            return;
        };
        let rect = placed.rect;
        if let Item::Tray { index } = placed.item {
            self.poke_the_tray(bar, index, rect, true, serial);
        }
    }

    fn touch_the_sound(&mut self, chip: Rect, x: i32, scale: i32) {
        match layout::on_the_sound_bar(chip, x, scale) {
            true => {
                spectre_status::Sound::set(layout::sound_percent(chip, x, scale));
            }
            false => {
                spectre_status::Sound::toggle_mute();
            }
        }
        self.sample();
    }

    fn menu_arrived(&mut self, service: String, menu: String, entries: Vec<menu::Entry>) {
        let Some(wish) = self.menu_wish.take() else {
            return;
        };
        if wish.service != service || wish.menu != menu {
            return;
        }
        if entries.is_empty() {
            tracing::info!(%service, "the tray icon has an empty menu");
            return;
        }
        let source = Source::Tray { service, menu };
        self.open_menu(wish.output, wish.anchor, wish.serial, entries, source);
    }

    fn open_menu(
        &mut self,
        output: wl_output::WlOutput,
        spot: Rect,
        serial: u32,
        entries: Vec<menu::Entry>,
        source: Source,
    ) {
        self.close_menu();
        let rows = menu::shown(&entries);
        if rows.is_empty() {
            return;
        }
        let Some(bar) = self.bars.iter().position(|bar| bar.output == output) else {
            return;
        };
        let Some(seat) = self.seat.clone() else {
            return;
        };

        let positioner = match XdgPositioner::new(&self.xdg_shell) {
            Ok(positioner) => positioner,
            Err(err) => {
                tracing::warn!(?err, "could not place the tray menu");
                return;
            }
        };
        let width = menu::width_of(&rows, &mut self.text);
        let height = menu::height_of(&rows, 1);
        let (anchor, gravity) = match self.config.panel.position {
            PanelPosition::Bottom => (xdg_positioner::Anchor::Top, xdg_positioner::Gravity::Top),
            PanelPosition::Top => (xdg_positioner::Anchor::Bottom, xdg_positioner::Gravity::Bottom),
            PanelPosition::Left => (xdg_positioner::Anchor::Right, xdg_positioner::Gravity::Right),
            PanelPosition::Right => (xdg_positioner::Anchor::Left, xdg_positioner::Gravity::Left),
        };
        positioner.set_size(width, height);
        positioner.set_anchor_rect(spot.x, spot.y, spot.w.max(1), spot.h.max(1));
        positioner.set_anchor(anchor);
        positioner.set_gravity(gravity);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::SlideX
                | xdg_positioner::ConstraintAdjustment::SlideY
                | xdg_positioner::ConstraintAdjustment::FlipX
                | xdg_positioner::ConstraintAdjustment::FlipY,
        );

        let qh = self.queue.clone();
        let surface = self.compositor.create_surface(&qh);
        let popup = match Popup::from_surface(None, &positioner, &qh, surface, &self.xdg_shell) {
            Ok(popup) => popup,
            Err(err) => {
                tracing::warn!(?err, "could not open the tray menu");
                return;
            }
        };
        self.bars[bar].layer.get_popup(popup.xdg_popup());
        popup.xdg_popup().grab(&seat, serial);
        popup.wl_surface().commit();

        let scale = self.bars[bar].scale;
        self.menu = Some(OpenMenu {
            source,
            levels: vec![MenuLevel {
                popup,
                rows,
                width,
                height,
                scale,
                hovered: None,
                opened_row: None,
                configured: false,
                canvas: Canvas::new(0, 0),
            }],
        });
    }

    fn open_submenu(&mut self, level: usize, row: usize) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        while open.levels.len() > level + 1 {
            open.levels.pop();
        }
        let parent = &open.levels[level];
        let rows = menu::shown(&parent.rows[row].children);
        if rows.is_empty() {
            return;
        }
        let positioner = match XdgPositioner::new(&self.xdg_shell) {
            Ok(positioner) => positioner,
            Err(_) => return,
        };
        let width = menu::width_of(&rows, &mut self.text);
        let height = menu::height_of(&rows, 1);
        let spots = menu::row_rects(&parent.rows, parent.width, 1);
        let spot = spots[row];
        positioner.set_size(width, height);
        positioner.set_anchor_rect(0, spot.y, parent.width.max(1), spot.h.max(1));
        positioner.set_anchor(xdg_positioner::Anchor::TopRight);
        positioner.set_gravity(xdg_positioner::Gravity::BottomRight);
        positioner.set_offset(0, -menu::PADDING);
        positioner.set_constraint_adjustment(
            xdg_positioner::ConstraintAdjustment::FlipX | xdg_positioner::ConstraintAdjustment::SlideY,
        );

        let qh = self.queue.clone();
        let surface = self.compositor.create_surface(&qh);
        let parent_surface = parent.popup.xdg_surface().clone();
        let scale = parent.scale;
        let made = Popup::from_surface(Some(&parent_surface), &positioner, &qh, surface, &self.xdg_shell);
        let popup = match made {
            Ok(popup) => popup,
            Err(err) => {
                tracing::warn!(?err, "could not open a submenu");
                return;
            }
        };
        popup.wl_surface().commit();
        open.levels[level].opened_row = Some(row);
        open.levels.push(MenuLevel {
            popup,
            rows,
            width,
            height,
            scale,
            hovered: None,
            opened_row: None,
            configured: false,
            canvas: Canvas::new(0, 0),
        });
    }

    fn close_menu(&mut self) {
        let Some(mut open) = self.menu.take() else {
            return;
        };
        while let Some(level) = open.levels.pop() {
            drop(level);
        }
    }

    fn menu_level_for(&self, surface: &wl_surface::WlSurface) -> Option<usize> {
        let open = self.menu.as_ref()?;
        open.levels.iter().position(|level| level.popup.wl_surface() == surface)
    }

    fn menu_pointer(&mut self, level: usize, event: &PointerEvent) {
        let (x, y) = (event.position.0 as i32, event.position.1 as i32);
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let current = &mut open.levels[level];
        let row = menu::row_at(&current.rows, current.width, 1, x, y);
        match event.kind {
            PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                if current.hovered != row {
                    current.hovered = row;
                    self.draw_menu(level);
                }
                let Some(row) = row else {
                    return;
                };
                let Some(open) = self.menu.as_ref() else {
                    return;
                };
                let current = &open.levels[level];
                let opens_more = current.rows[row].opens_more();
                let already = current.opened_row == Some(row) && open.levels.len() > level + 1;
                if opens_more && !already {
                    self.open_submenu(level, row);
                } else if !opens_more && open.levels.len() > level + 1 {
                    if let Some(open) = self.menu.as_mut() {
                        while open.levels.len() > level + 1 {
                            open.levels.pop();
                        }
                        open.levels[level].opened_row = None;
                    }
                }
            }
            PointerEventKind::Leave { .. } => {
                let keep = current.opened_row;
                if current.hovered != keep {
                    current.hovered = keep;
                    self.draw_menu(level);
                }
            }
            PointerEventKind::Release { button, .. } if button == BTN_LEFT || button == BTN_RIGHT => {
                let Some(row) = row else {
                    return;
                };
                if current.rows[row].opens_more() {
                    return;
                }
                self.pick(level, row);
            }
            _ => {}
        }
    }

    fn pick(&mut self, level: usize, row: usize) {
        let Some(open) = self.menu.as_ref() else {
            return;
        };
        let id = open.levels[level].rows[row].id;
        match &open.source {
            Source::Tray { service, menu } => {
                let order = tray::Command::Pick { service: service.clone(), menu: menu.clone(), id };
                if let Some(orders) = self.tray.as_ref() {
                    let _ = orders.send(order);
                }
            }
            Source::Session => {
                self.close_menu();
                self.leave_session(id);
                return;
            }
        }
        self.close_menu();
    }

    fn session_entries(&mut self) -> Vec<menu::Entry> {
        if let Some(entries) = self.session_menu.as_ref() {
            return entries.clone();
        }
        let mut entries = menu::session_entries();
        tray::add_icons(&mut entries, &mut icons::Icons::new());
        self.session_menu = Some(entries.clone());
        entries
    }

    fn leave_session(&mut self, id: i32) {
        match id {
            menu::LOCK => self.send(Request::LockSession),
            menu::LOG_OUT => self.send(Request::Quit),
            menu::SLEEP => {
                self.send(Request::LockSession);
                self.run("sleep 1; systemctl suspend");
            }
            menu::RESTART => self.run("systemctl reboot"),
            menu::SHUT_DOWN => self.run("systemctl poweroff"),
            _ => {}
        }
    }

    fn run(&mut self, command: &str) {
        let result = std::process::Command::new("sh")
            .arg("-c")
            .arg(command)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn();
        match result {
            Ok(child) => self.spawned.push(child),
            Err(err) => tracing::warn!(?err, %command, "could not run"),
        }
    }

    fn step_back(&mut self) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        if open.levels.len() <= 1 {
            self.close_menu();
            return;
        }
        open.levels.pop();
        let last = open.levels.len() - 1;
        open.levels[last].opened_row = None;
    }

    fn go_into(&mut self, level: usize, row: usize) {
        self.open_submenu(level, row);
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let Some(child) = open.levels.get_mut(level + 1) else {
            return;
        };
        child.hovered = menu::next_row(&child.rows, None, 1);
        self.draw_menu(level + 1);
    }

    fn menu_key(&mut self, key: Keysym) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let level = open.levels.len() - 1;
        let current = &mut open.levels[level];
        let hovered = current.hovered;
        match key {
            Keysym::Escape => self.step_back(),
            Keysym::Left if level > 0 => self.step_back(),
            Keysym::Down | Keysym::Up => {
                let step = if key == Keysym::Down { 1 } else { -1 };
                current.hovered = menu::next_row(&current.rows, hovered, step);
                self.draw_menu(level);
            }
            Keysym::Right | Keysym::Return | Keysym::KP_Enter | Keysym::space => {
                let Some(row) = hovered else {
                    return;
                };
                if current.rows[row].opens_more() {
                    self.go_into(level, row);
                } else if key != Keysym::Right {
                    self.pick(level, row);
                }
            }
            _ => {}
        }
    }

    fn draw_menu(&mut self, level: usize) {
        let Some(open) = self.menu.as_mut() else {
            return;
        };
        let Some(current) = open.levels.get_mut(level) else {
            return;
        };
        if !current.configured {
            return;
        }
        let scale = current.scale.max(1);
        let (width, height) = (current.width * scale, current.height * scale);
        current.canvas.resize(width, height);
        menu::draw(&mut current.canvas, &mut self.text, &current.rows, current.hovered, &self.config.theme, scale);

        let Ok((buffer, target)) =
            self.pool.create_buffer(width, height, width * 4, wl_shm::Format::Argb8888)
        else {
            tracing::warn!("could not get a buffer for the tray menu");
            return;
        };
        let bytes = current.canvas.as_bytes();
        let len = target.len().min(bytes.len());
        target[..len].copy_from_slice(&bytes[..len]);

        let surface = current.popup.wl_surface();
        surface.set_buffer_scale(scale);
        surface.damage_buffer(0, 0, width, height);
        if let Err(err) = buffer.attach_to(surface) {
            tracing::warn!(?err, "could not attach the tray menu");
            return;
        }
        surface.commit();
    }

    fn nothing_to_draw(&self) -> bool {
        crate::layout::nothing_to_show(&self.desktop)
    }

    fn redraw_if_needed(&mut self) {
        for index in 0..self.bars.len() {
            let bar = &self.bars[index];
            if bar.dirty && bar.configured && bar.width > 0 {
                self.draw(index);
            }
        }
    }

    fn draw(&mut self, index: usize) {
        let several = self.bars.len() > 1;
        let bar = &mut self.bars[index];
        bar.dirty = false;
        let (width, height) = (bar.width * bar.scale, bar.height * bar.scale);
        bar.canvas.resize(width, height);

        let mut desktop = self.desktop.clone();
        if several {
            desktop.windows.retain(|window| window.output.is_empty() || window.output == bar.name);
        }

        let time = self.clock.time.clone();
        let date = self.clock.date.clone();
        let resources = self.readout.label();
        let (cpu, memory) = self.readout.parts();
        let vertical = matches!(
            self.config.panel.position,
            PanelPosition::Left | PanelPosition::Right
        );
        let show_resources = if vertical {
            bar.height >= 420
        } else {
            bar.width >= 900
        };

        let mut mono = |text: &str, size: f32| -> i32 {
            let label = Label::new(text).size(size).family(spectre_text::FontFamily::Monospace);
            self.text.measure(&label).0 as i32
        };
        let battery_text = match self.status.battery {
            Some(battery) => battery.label(),
            None => String::new(),
        };
        let measured = layout::Measured {
            clock: mono(&time, draw::LABEL_SIZE).max(mono(&date, draw::DATE_SIZE)),
            resources: mono(&resources, draw::DATE_SIZE + 1.0),
            battery: mono(&battery_text, draw::DATE_SIZE + 1.0),
        };

        let text = &mut self.text;
        let logical = if vertical {
            layout::layout_vertical(bar.width, bar.height, &desktop, show_resources)
        } else {
            layout::layout(
                bar.width,
                bar.height,
                &desktop,
                &measured,
                &self.status,
                |title| text.measure(&Label::new(title).size(draw::LABEL_SIZE)).0 as i32,
                show_resources,
            )
        };
        let items = layout::scaled(logical, bar.scale);
        let scale = bar.scale as f32;

        let elapsed = self.started.elapsed().as_secs_f64();
        let pattern = draw::panel_pattern(&self.config.theme);
        bar.mask.prepare_scrolling(width, height, &pattern, pattern.phase(elapsed), scale);
        let frame = draw::Frame {
            theme: &self.config.theme,
            pointer: bar.pointer_position.map(|(x, y)| (x * bar.scale, y * bar.scale)),
            time: &time,
            date: &date,
            resources: &resources,
            cpu: &cpu,
            memory: &memory,
            mask: &bar.mask,
            color_phase: pattern.color_phase(elapsed),
            position: self.config.panel.position,
            tray: &self.tray_items,
            opacity: self.config.panel.opacity,
            scale: bar.scale,
        };
        draw::draw(&mut bar.canvas, &mut self.text, &items, &frame);
        bar.items = items;

        let stride = width * 4;
        let Ok((buffer, target)) =
            self.pool.create_buffer(width, height, stride, wl_shm::Format::Argb8888)
        else {
            tracing::warn!("could not get a buffer for the panel");
            return;
        };
        let bytes = bar.canvas.as_bytes();
        if let Some(path) = std::env::var_os("SPECTRE_DUMP") {
            if !self.dumped {
                self.dumped = true;
                let header = format!("{width} {height}\n");
                let mut out = header.into_bytes();
                out.extend_from_slice(bytes);
                let _ = std::fs::write(path, out);
            }
        }
        let len = target.len().min(bytes.len());
        target[..len].copy_from_slice(&bytes[..len]);

        let surface = bar.layer.wl_surface();
        surface.set_buffer_scale(bar.scale);
        surface.damage_buffer(0, 0, width, height);
        if let Err(err) = buffer.attach_to(surface) {
            tracing::warn!(?err, "could not attach the panel buffer");
            return;
        }
        bar.layer.commit();
    }
}

impl CompositorHandler for Panel {
    fn scale_factor_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        surface: &wl_surface::WlSurface,
        new_factor: i32,
    ) {
        let Some(index) = self.bar_for_surface(surface) else {
            return;
        };
        let scale = new_factor.max(1);
        let bar = &mut self.bars[index];
        if scale != bar.scale {
            bar.scale = scale;
            bar.dirty = true;
            self.redraw_if_needed();
        }
    }

    fn transform_changed(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _new_transform: wl_output::Transform,
    ) {
    }

    fn frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _time: u32,
    ) {
        self.redraw_if_needed();
    }

    fn surface_enter(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }

    fn surface_leave(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _surface: &wl_surface::WlSurface,
        _output: &wl_output::WlOutput,
    ) {
    }
}

impl LayerShellHandler for Panel {
    fn closed(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, layer: &LayerSurface) {
        self.bars.retain(|bar| &bar.layer != layer);
        if self.bars.is_empty() {
            tracing::info!("no screen left for the panel");
        }
    }

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        layer: &LayerSurface,
        configure: LayerSurfaceConfigure,
        _serial: u32,
    ) {
        let Some(bar) = self.bars.iter_mut().find(|bar| &bar.layer == layer) else {
            return;
        };
        let (w, h) = configure.new_size;
        tracing::debug!(w, h, name = %bar.name, "layer surface configured");
        bar.width = if w == 0 { bar.width.max(1) } else { w as i32 };
        if h != 0 {
            bar.height = h as i32;
        }
        bar.configured = true;
        bar.dirty = true;
        self.redraw_if_needed();
    }
}

impl PopupHandler for Panel {
    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        popup: &Popup,
        _config: PopupConfigure,
    ) {
        let Some(level) = self.menu_level_for(popup.wl_surface()) else {
            return;
        };
        if let Some(open) = self.menu.as_mut() {
            open.levels[level].configured = true;
        }
        self.draw_menu(level);
    }

    fn done(&mut self, _conn: &Connection, _qh: &QueueHandle<Self>, popup: &Popup) {
        let Some(level) = self.menu_level_for(popup.wl_surface()) else {
            return;
        };
        if level == 0 {
            self.close_menu();
            return;
        }
        if let Some(open) = self.menu.as_mut() {
            while open.levels.len() > level {
                open.levels.pop();
            }
            open.levels[level - 1].opened_row = None;
        }
    }
}

impl WindowHandler for Panel {
    fn request_close(&mut self, _c: &Connection, _q: &QueueHandle<Self>, _w: &Window) {}

    fn configure(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _window: &Window,
        _configure: WindowConfigure,
        _serial: u32,
    ) {
    }
}

impl KeyboardHandler for Panel {
    fn enter(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _s: &wl_surface::WlSurface,
        _serial: u32,
        _raw: &[u32],
        _keysyms: &[Keysym],
    ) {
    }

    fn leave(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _s: &wl_surface::WlSurface,
        _serial: u32,
    ) {
    }

    fn press_key(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.menu_key(event.keysym);
    }

    fn release_key(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _event: KeyEvent,
    ) {
    }

    fn repeat_key(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _serial: u32,
        event: KeyEvent,
    ) {
        self.menu_key(event.keysym);
    }

    fn update_modifiers(
        &mut self,
        _c: &Connection,
        _q: &QueueHandle<Self>,
        _k: &wl_keyboard::WlKeyboard,
        _serial: u32,
        _modifiers: Modifiers,
        _raw: RawModifiers,
        _layout: u32,
    ) {
    }
}

impl OutputHandler for Panel {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }

    fn new_output(&mut self, _c: &Connection, qh: &QueueHandle<Self>, output: wl_output::WlOutput) {
        if self.bars.iter().any(|bar| bar.output == output) {
            return;
        }
        self.add_bar(qh, output);
    }

    fn update_output(&mut self, _c: &Connection, _q: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let name = self.output_name(&output);
        if let Some(bar) = self.bars.iter_mut().find(|bar| bar.output == output) {
            if bar.name != name {
                bar.name = name;
                bar.dirty = true;
            }
        }
        self.redraw_if_needed();
    }

    fn output_destroyed(&mut self, _c: &Connection, _q: &QueueHandle<Self>, output: wl_output::WlOutput) {
        let gone = self.menu_wish.as_ref().is_some_and(|wish| wish.output == output);
        if gone {
            self.menu_wish = None;
        }
        self.close_menu();
        self.bars.retain(|bar| bar.output != output);
        self.mark_all();
    }
}

impl SeatHandler for Panel {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }

    fn new_seat(&mut self, _c: &Connection, _q: &QueueHandle<Self>, _s: wl_seat::WlSeat) {}

    fn new_capability(
        &mut self,
        _conn: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer && self.pointer.is_none() {
            match self.seat_state.get_pointer(qh, &seat) {
                Ok(pointer) => {
                    self.pointer = Some(pointer);
                    self.seat = Some(seat.clone());
                }
                Err(err) => tracing::warn!(?err, "no pointer for the panel"),
            }
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            match self.seat_state.get_keyboard(qh, &seat, None) {
                Ok(keyboard) => self.keyboard = Some(keyboard),
                Err(err) => tracing::warn!(?err, "no keyboard for the tray menus"),
            }
        }
    }

    fn remove_capability(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Pointer {
            if let Some(pointer) = self.pointer.take() {
                pointer.release();
            }
            for bar in &mut self.bars {
                bar.pointer_position = None;
                bar.dirty = true;
            }
        }
        if capability == Capability::Keyboard {
            if let Some(keyboard) = self.keyboard.take() {
                keyboard.release();
            }
        }
    }

    fn remove_seat(&mut self, _c: &Connection, _q: &QueueHandle<Self>, _s: wl_seat::WlSeat) {}
}

impl PointerHandler for Panel {
    fn pointer_frame(
        &mut self,
        _conn: &Connection,
        _qh: &QueueHandle<Self>,
        _pointer: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if let Some(level) = self.menu_level_for(&event.surface) {
                self.menu_pointer(level, event);
                continue;
            }
            let Some(index) = self.bar_for_surface(&event.surface) else {
                continue;
            };
            let (x, y) = (event.position.0 as i32, event.position.1 as i32);
            let scale = self.bars[index].scale;
            match event.kind {
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    let bar = &mut self.bars[index];
                    if bar.pointer_position != Some((x, y)) {
                        bar.pointer_position = Some((x, y));
                        bar.dirty = true;
                    }
                }
                PointerEventKind::Leave { .. } => {
                    let bar = &mut self.bars[index];
                    bar.pointer_position = None;
                    bar.dirty = true;
                }
                PointerEventKind::Press { button, serial, .. } if button == BTN_LEFT => {
                    self.click(index, x * scale, y * scale, serial);
                }
                PointerEventKind::Press { button, serial, .. } if button == BTN_RIGHT => {
                    self.right_click(index, x * scale, y * scale, serial);
                }
                PointerEventKind::Axis { vertical, .. } => {
                    let steps = wheel_steps(&vertical);
                    if steps != 0 {
                        self.scroll_over(index, x * scale, y * scale, steps);
                    }
                }
                _ => {}
            }
        }
        self.redraw_if_needed();
    }
}

impl ShmHandler for Panel {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

impl ProvidesRegistryState for Panel {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }

    registry_handlers![OutputState, SeatState];
}

delegate_registry!(Panel);
smithay_client_toolkit::delegate_dispatch2!(Panel);

fn wheel_steps(axis: &smithay_client_toolkit::seat::pointer::AxisScroll) -> i32 {
    if axis.value120 != 0 {
        return axis.value120 / 120;
    }
    axis.discrete
}
