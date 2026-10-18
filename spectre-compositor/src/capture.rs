use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

use smithay::backend::renderer::element::surface::WaylandSurfaceRenderElement;
use smithay::backend::renderer::element::{AsRenderElements, RenderElement};
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::desktop::Window;
use smithay::output::Output;
use smithay::reexports::wayland_protocols::ext::image_capture_source::v1::server::{
    ext_foreign_toplevel_image_capture_source_manager_v1::{self, ExtForeignToplevelImageCaptureSourceManagerV1},
    ext_image_capture_source_v1::{self, ExtImageCaptureSourceV1},
    ext_output_image_capture_source_manager_v1::{self, ExtOutputImageCaptureSourceManagerV1},
};
use smithay::reexports::wayland_protocols::ext::image_copy_capture::v1::server::{
    ext_image_copy_capture_cursor_session_v1::{self, ExtImageCopyCaptureCursorSessionV1},
    ext_image_copy_capture_frame_v1::{self, ExtImageCopyCaptureFrameV1, FailureReason},
    ext_image_copy_capture_manager_v1::{self, ExtImageCopyCaptureManagerV1, Options},
    ext_image_copy_capture_session_v1::{self, ExtImageCopyCaptureSessionV1},
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_output::{Transform, WlOutput};
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{IsAlive, Physical, Point, Rectangle, Scale, Size};
use smithay::wayland::foreign_toplevel_list::{
    ForeignToplevelHandle, ForeignToplevelListHandler, ForeignToplevelListState,
};

use crate::render::cube;
use crate::screencopy::{copy_into, fits, monotonic_now};
use crate::state::Spectre;

const CLEAR: [f32; 4] = [0.0, 0.0, 0.0, 0.0];
const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

#[derive(Debug, Clone, PartialEq)]
pub enum Target {
    Output(Output),
    Window(String),
    Nothing,
}

pub struct SessionData {
    target: Target,
    cursor: bool,
}

pub struct Session {
    object: ExtImageCopyCaptureSessionV1,
    size: Size<i32, Physical>,
    served: bool,
}

pub struct FrameData {
    session: ExtImageCopyCaptureSessionV1,
    buffer: Mutex<Option<WlBuffer>>,
    captured: AtomicBool,
}

pub struct Frame {
    object: ExtImageCopyCaptureFrameV1,
    buffer: WlBuffer,
    target: Target,
    cursor: bool,
    size: Size<i32, Physical>,
}

pub fn make_globals(display: &DisplayHandle) -> ForeignToplevelListState {
    display.create_global::<Spectre, ExtOutputImageCaptureSourceManagerV1, ()>(1, ());
    display.create_global::<Spectre, ExtForeignToplevelImageCaptureSourceManagerV1, ()>(1, ());
    display.create_global::<Spectre, ExtImageCopyCaptureManagerV1, ()>(1, ());
    ForeignToplevelListState::new::<Spectre>(display)
}

fn send_constraints(session: &ExtImageCopyCaptureSessionV1, size: Size<i32, Physical>) {
    session.buffer_size(size.w as u32, size.h as u32);
    session.shm_format(wl_shm::Format::Argb8888);
    session.shm_format(wl_shm::Format::Xrgb8888);
    session.done();
}

impl Spectre {
    pub fn sync_toplevels(&mut self) {
        let mut windows: Vec<Window> = self.workspaces.windows().cloned().collect();
        for (window, _) in &self.minimized {
            windows.push(window.clone());
        }

        let mut kept = Vec::new();
        for (window, handle) in std::mem::take(&mut self.toplevels) {
            if windows.contains(&window) && window.alive() {
                kept.push((window, handle));
            } else {
                self.toplevel_list.remove_toplevel(&handle);
            }
        }
        for window in windows {
            let title = self.window_title(&window);
            let app_id = self.window_app_id(&window);
            let mut known = None;
            for (other, handle) in &kept {
                if *other == window {
                    known = Some(handle.clone());
                }
            }
            match known {
                Some(handle) => {
                    if handle.title() != title || handle.app_id() != app_id {
                        handle.send_title(&title);
                        handle.send_app_id(&app_id);
                        handle.send_done();
                    }
                }
                None => {
                    let handle = self.toplevel_list.new_toplevel::<Spectre>(title, app_id);
                    kept.push((window, handle));
                }
            }
        }
        self.toplevels = kept;
        self.check_capture_sessions();
    }

    pub fn toplevel_identifier(&self, window: &Window) -> Option<String> {
        for (other, handle) in &self.toplevels {
            if other == window {
                return Some(handle.identifier());
            }
        }
        None
    }

    fn window_by_identifier(&self, identifier: &str) -> Option<Window> {
        for (window, handle) in &self.toplevels {
            if handle.identifier() == identifier {
                return Some(window.clone());
            }
        }
        None
    }

    fn window_scale(&self, window: &Window) -> f64 {
        let outputs = self.workspaces.active().outputs_for_element(window);
        let mut scale = 1.0;
        for output in outputs {
            scale = output.current_scale().fractional_scale().max(scale);
        }
        scale
    }

    fn capture_size(&self, target: &Target) -> Option<Size<i32, Physical>> {
        match target {
            Target::Output(output) => {
                if !self.outputs().contains(output) {
                    return None;
                }
                output.current_mode().map(|mode| mode.size)
            }
            Target::Window(identifier) => {
                let window = self.window_by_identifier(identifier)?;
                let size = window.geometry().size.to_f64();
                let physical = size.to_physical(self.window_scale(&window)).to_i32_round();
                if physical.w <= 0 || physical.h <= 0 {
                    return None;
                }
                Some(physical)
            }
            Target::Nothing => None,
        }
    }

    fn check_capture_sessions(&mut self) {
        let mut kept = Vec::new();
        for mut session in std::mem::take(&mut self.capture_sessions) {
            if !session.object.is_alive() {
                continue;
            }
            let Some(data) = session.object.data::<SessionData>() else {
                continue;
            };
            let Some(size) = self.capture_size(&data.target) else {
                session.object.stopped();
                self.fail_frames_of(&session.object, FailureReason::Stopped);
                continue;
            };
            if size != session.size {
                session.size = size;
                send_constraints(&session.object, size);
            }
            kept.push(session);
        }
        self.capture_sessions = kept;
    }

    fn fail_frames_of(&mut self, session: &ExtImageCopyCaptureSessionV1, reason: FailureReason) {
        let mut kept = Vec::new();
        for frame in std::mem::take(&mut self.capture_frames) {
            let belongs = frame.object.data::<FrameData>().map(|data| &data.session == session);
            if belongs.unwrap_or(false) {
                frame.object.failed(reason);
            } else {
                kept.push(frame);
            }
        }
        self.capture_frames = kept;
    }

    fn start_capture(&mut self, frame: &ExtImageCopyCaptureFrameV1, data: &FrameData) {
        let Some(buffer) = data.buffer.lock().unwrap().clone() else {
            frame.post_error(ext_image_copy_capture_frame_v1::Error::NoBuffer, "capture without a buffer");
            return;
        };
        let Some(session_data) = data.session.data::<SessionData>() else {
            frame.failed(FailureReason::Stopped);
            return;
        };
        let mut found = None;
        for (index, session) in self.capture_sessions.iter().enumerate() {
            if session.object == data.session {
                found = Some(index);
            }
        }
        let Some(index) = found else {
            frame.failed(FailureReason::Stopped);
            return;
        };
        let size = self.capture_sessions[index].size;
        let whole = Rectangle::from_size(size);
        let fitting = smithay::wayland::shm::with_buffer_contents(&buffer, |_, _, shape| {
            fits(shape.width, shape.height, shape.stride, shape.format, whole)
        });
        if !fitting.unwrap_or(false) {
            frame.failed(FailureReason::BufferConstraints);
            return;
        }
        if !self.capture_sessions[index].served {
            self.capture_sessions[index].served = true;
            self.mark_dirty();
        }
        self.capture_frames.push(Frame {
            object: frame.clone(),
            buffer,
            target: session_data.target.clone(),
            cursor: session_data.cursor,
            size,
        });
    }

    pub fn serve_captures<E>(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        elements: &[E],
        cursor_elements: usize,
    ) where
        E: RenderElement<GlesRenderer>,
    {
        if self.capture_frames.is_empty() {
            return;
        }
        let mut waiting = Vec::new();
        let mut ready = Vec::new();
        for frame in std::mem::take(&mut self.capture_frames) {
            if !frame.object.is_alive() {
                continue;
            }
            let ours = match &frame.target {
                Target::Output(wanted) => wanted == output,
                Target::Window(_) => true,
                Target::Nothing => false,
            };
            if ours {
                ready.push(frame);
            } else {
                waiting.push(frame);
            }
        }
        self.capture_frames = waiting;

        let without_cursor = elements.get(cursor_elements..).unwrap_or(elements);
        for frame in ready {
            let picture = match &frame.target {
                Target::Output(_) if frame.cursor => cube::capture(renderer, frame.size, elements, BLACK),
                Target::Output(_) => cube::capture(renderer, frame.size, without_cursor, BLACK),
                Target::Window(identifier) => self.picture_of_window(renderer, identifier, frame.size),
                Target::Nothing => None,
            };
            let Some(texture) = picture else {
                frame.object.failed(FailureReason::Unknown);
                continue;
            };
            if !copy_into(renderer, &texture, Rectangle::from_size(frame.size), &frame.buffer) {
                frame.object.failed(FailureReason::Unknown);
                continue;
            }
            frame.object.transform(Transform::Normal);
            frame.object.damage(0, 0, frame.size.w, frame.size.h);
            let (seconds, nanos) = monotonic_now();
            frame.object.presentation_time((seconds >> 32) as u32, seconds as u32, nanos);
            frame.object.ready();
        }
    }

    fn picture_of_window(
        &self,
        renderer: &mut GlesRenderer,
        identifier: &str,
        size: Size<i32, Physical>,
    ) -> Option<smithay::backend::renderer::gles::GlesTexture> {
        let window = self.window_by_identifier(identifier)?;
        let scale = self.window_scale(&window);
        let corner = window.geometry().loc;
        let location: Point<i32, Physical> = (Point::from((0, 0)) - corner).to_physical_precise_round(scale);
        let elements: Vec<WaylandSurfaceRenderElement<GlesRenderer>> =
            window.render_elements(renderer, location, Scale::from(scale), 1.0);
        cube::capture(renderer, size, &elements, CLEAR)
    }
}

impl ForeignToplevelListHandler for Spectre {
    fn foreign_toplevel_list_state(&mut self) -> &mut ForeignToplevelListState {
        &mut self.toplevel_list
    }
}

smithay::delegate_foreign_toplevel_list!(Spectre);

impl GlobalDispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Spectre {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ExtOutputImageCaptureSourceManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ExtOutputImageCaptureSourceManagerV1, ()> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _manager: &ExtOutputImageCaptureSourceManagerV1,
        request: ext_output_image_capture_source_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_output_image_capture_source_manager_v1::Request::CreateSource { source, output } = request {
            data_init.init(source, target_of_output(&output));
        }
    }
}

fn target_of_output(output: &WlOutput) -> Target {
    match Output::from_resource(output) {
        Some(output) => Target::Output(output),
        None => Target::Nothing,
    }
}

impl GlobalDispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Spectre {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ExtForeignToplevelImageCaptureSourceManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ExtForeignToplevelImageCaptureSourceManagerV1, ()> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _manager: &ExtForeignToplevelImageCaptureSourceManagerV1,
        request: ext_foreign_toplevel_image_capture_source_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_foreign_toplevel_image_capture_source_manager_v1::Request::CreateSource {
            source,
            toplevel_handle,
        } = request
        {
            let target = match ForeignToplevelHandle::from_resource(&toplevel_handle) {
                Some(handle) => Target::Window(handle.identifier()),
                None => Target::Nothing,
            };
            data_init.init(source, target);
        }
    }
}

impl Dispatch<ExtImageCaptureSourceV1, Target> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _source: &ExtImageCaptureSourceV1,
        _request: ext_image_capture_source_v1::Request,
        _data: &Target,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
    }
}

impl GlobalDispatch<ExtImageCopyCaptureManagerV1, ()> for Spectre {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ExtImageCopyCaptureManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ExtImageCopyCaptureManagerV1, ()> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        _manager: &ExtImageCopyCaptureManagerV1,
        request: ext_image_copy_capture_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_manager_v1::Request::CreateSession { session, source, options } => {
                let target = source.data::<Target>().cloned().unwrap_or(Target::Nothing);
                let mut cursor = false;
                if let Ok(options) = options.into_result() {
                    cursor = options.contains(Options::PaintCursors);
                }
                let size = state.capture_size(&target);
                let object = data_init.init(session, SessionData { target, cursor });
                let Some(size) = size else {
                    object.stopped();
                    return;
                };
                send_constraints(&object, size);
                state.capture_sessions.push(Session { object, size, served: false });
            }
            ext_image_copy_capture_manager_v1::Request::CreatePointerCursorSession { session, .. } => {
                data_init.init(session, ());
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureSessionV1, SessionData> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        session: &ExtImageCopyCaptureSessionV1,
        request: ext_image_copy_capture_session_v1::Request,
        _data: &SessionData,
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_session_v1::Request::CreateFrame { frame } => {
                let data = FrameData {
                    session: session.clone(),
                    buffer: Mutex::new(None),
                    captured: AtomicBool::new(false),
                };
                data_init.init(frame, data);
            }
            ext_image_copy_capture_session_v1::Request::Destroy => {
                state.capture_sessions.retain(|known| known.object != *session);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureFrameV1, FrameData> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        frame: &ExtImageCopyCaptureFrameV1,
        request: ext_image_copy_capture_frame_v1::Request,
        data: &FrameData,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        match request {
            ext_image_copy_capture_frame_v1::Request::AttachBuffer { buffer } => {
                *data.buffer.lock().unwrap() = Some(buffer);
            }
            ext_image_copy_capture_frame_v1::Request::Capture => {
                if data.captured.swap(true, Ordering::SeqCst) {
                    frame.post_error(ext_image_copy_capture_frame_v1::Error::AlreadyCaptured, "captured twice");
                    return;
                }
                state.start_capture(frame, data);
            }
            ext_image_copy_capture_frame_v1::Request::Destroy => {
                state.capture_frames.retain(|known| known.object != *frame);
            }
            _ => {}
        }
    }
}

impl Dispatch<ExtImageCopyCaptureCursorSessionV1, ()> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _cursor: &ExtImageCopyCaptureCursorSessionV1,
        request: ext_image_copy_capture_cursor_session_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        if let ext_image_copy_capture_cursor_session_v1::Request::GetCaptureSession { session } = request {
            let object = data_init.init(session, SessionData { target: Target::Nothing, cursor: false });
            object.stopped();
        }
    }
}
