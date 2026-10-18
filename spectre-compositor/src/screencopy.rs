use smithay::backend::allocator::Fourcc;
use smithay::backend::renderer::element::RenderElement;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::backend::renderer::ExportMem;
use smithay::output::Output;
use smithay::reexports::wayland_protocols_wlr::screencopy::v1::server::{
    zwlr_screencopy_frame_v1::{self, ZwlrScreencopyFrameV1},
    zwlr_screencopy_manager_v1::{self, ZwlrScreencopyManagerV1},
};
use smithay::reexports::wayland_server::protocol::wl_buffer::WlBuffer;
use smithay::reexports::wayland_server::protocol::wl_shm;
use smithay::reexports::wayland_server::{
    Client, DataInit, Dispatch, DisplayHandle, GlobalDispatch, New, Resource,
};
use smithay::utils::{Buffer, Logical, Physical, Point, Rectangle, Size};

use crate::render::cube;
use crate::state::Spectre;

const VERSION: u32 = 3;

pub struct FrameData {
    output: Option<Output>,
    crop: Rectangle<i32, Physical>,
    cursor: bool,
}

pub struct Copy {
    frame: ZwlrScreencopyFrameV1,
    buffer: WlBuffer,
    output: Output,
    crop: Rectangle<i32, Physical>,
    cursor: bool,
    with_damage: bool,
}

pub fn make_global(display: &DisplayHandle) {
    display.create_global::<Spectre, ZwlrScreencopyManagerV1, ()>(VERSION, ());
}

pub fn physical_crop(
    region: Option<Rectangle<i32, Logical>>,
    size: Size<i32, Physical>,
    scale: f64,
) -> Rectangle<i32, Physical> {
    let whole = Rectangle::from_size(size);
    let Some(region) = region else {
        return whole;
    };
    let wanted: Rectangle<i32, Physical> = region.to_physical_precise_round(scale);
    wanted.intersection(whole).unwrap_or(Rectangle::from_size(Size::from((0, 0))))
}

pub fn fits(width: i32, height: i32, stride: i32, format: wl_shm::Format, crop: Rectangle<i32, Physical>) -> bool {
    let right_format = format == wl_shm::Format::Argb8888 || format == wl_shm::Format::Xrgb8888;
    right_format && width == crop.size.w && height == crop.size.h && stride >= width * 4
}

pub fn rgba_rows_to_bgra(source: &[u8], width: usize, height: usize, target: &mut [u8], stride: usize) {
    for row in 0..height {
        for column in 0..width {
            let from = (row * width + column) * 4;
            let to = row * stride + column * 4;
            if from + 4 > source.len() || to + 4 > target.len() {
                return;
            }
            target[to] = source[from + 2];
            target[to + 1] = source[from + 1];
            target[to + 2] = source[from];
            target[to + 3] = source[from + 3];
        }
    }
}

impl GlobalDispatch<ZwlrScreencopyManagerV1, ()> for Spectre {
    fn bind(
        _state: &mut Self,
        _display: &DisplayHandle,
        _client: &Client,
        resource: New<ZwlrScreencopyManagerV1>,
        _data: &(),
        data_init: &mut DataInit<'_, Self>,
    ) {
        data_init.init(resource, ());
    }
}

impl Dispatch<ZwlrScreencopyManagerV1, ()> for Spectre {
    fn request(
        _state: &mut Self,
        _client: &Client,
        _manager: &ZwlrScreencopyManagerV1,
        request: zwlr_screencopy_manager_v1::Request,
        _data: &(),
        _display: &DisplayHandle,
        data_init: &mut DataInit<'_, Self>,
    ) {
        let (frame, cursor, output, region) = match request {
            zwlr_screencopy_manager_v1::Request::CaptureOutput { frame, overlay_cursor, output } => {
                (frame, overlay_cursor != 0, output, None)
            }
            zwlr_screencopy_manager_v1::Request::CaptureOutputRegion {
                frame,
                overlay_cursor,
                output,
                x,
                y,
                width,
                height,
            } => {
                let region = Rectangle::new(Point::from((x, y)), Size::from((width, height)));
                (frame, overlay_cursor != 0, output, Some(region))
            }
            zwlr_screencopy_manager_v1::Request::Destroy => return,
            _ => return,
        };
        let known = Output::from_resource(&output);
        let size_and_scale = known.as_ref().and_then(|output| {
            let mode = output.current_mode()?;
            Some((mode.size, output.current_scale().fractional_scale()))
        });
        let (Some(output), Some((size, scale))) = (known, size_and_scale) else {
            let nothing = Rectangle::from_size(Size::from((0, 0)));
            let frame = data_init.init(frame, FrameData { output: None, crop: nothing, cursor });
            frame.failed();
            return;
        };
        let crop = physical_crop(region, size, scale);
        let frame = data_init.init(frame, FrameData { output: Some(output), crop, cursor });
        if crop.size.w <= 0 || crop.size.h <= 0 {
            frame.failed();
            return;
        }
        let (width, height) = (crop.size.w as u32, crop.size.h as u32);
        frame.buffer(wl_shm::Format::Argb8888, width, height, width * 4);
        if frame.version() >= 3 {
            frame.buffer_done();
        }
    }
}

impl Dispatch<ZwlrScreencopyFrameV1, FrameData> for Spectre {
    fn request(
        state: &mut Self,
        _client: &Client,
        frame: &ZwlrScreencopyFrameV1,
        request: zwlr_screencopy_frame_v1::Request,
        data: &FrameData,
        _display: &DisplayHandle,
        _data_init: &mut DataInit<'_, Self>,
    ) {
        let (buffer, with_damage) = match request {
            zwlr_screencopy_frame_v1::Request::Copy { buffer } => (buffer, false),
            zwlr_screencopy_frame_v1::Request::CopyWithDamage { buffer } => (buffer, true),
            _ => return,
        };
        let Some(output) = data.output.clone() else {
            frame.failed();
            return;
        };
        let crop = data.crop;
        let fitting = smithay::wayland::shm::with_buffer_contents(&buffer, |_, _, shape| {
            fits(shape.width, shape.height, shape.stride, shape.format, crop)
        });
        if !fitting.unwrap_or(false) {
            tracing::debug!("a screen copy came with a buffer that does not fit");
            frame.failed();
            return;
        }
        state.screen_copies.push(Copy {
            frame: frame.clone(),
            buffer,
            output,
            crop,
            cursor: data.cursor,
            with_damage,
        });
        if !with_damage {
            state.mark_dirty();
        }
    }
}

impl Spectre {
    pub fn serve_screen_copies<E>(
        &mut self,
        renderer: &mut GlesRenderer,
        output: &Output,
        elements: &[E],
        cursor_elements: usize,
        size: Size<i32, Physical>,
    ) where
        E: RenderElement<GlesRenderer>,
    {
        if self.screen_copies.is_empty() {
            return;
        }
        let mut mine = Vec::new();
        let mut others = Vec::new();
        for copy in self.screen_copies.drain(..) {
            if !copy.frame.is_alive() {
                continue;
            }
            if copy.output == *output {
                mine.push(copy);
            } else {
                others.push(copy);
            }
        }
        self.screen_copies = others;
        if mine.is_empty() {
            return;
        }

        let without_cursor = elements.get(cursor_elements..).unwrap_or(elements);
        let mut with_pointer = None;
        let mut plain = None;
        for copy in mine {
            let picture = match copy.cursor {
                true => with_pointer.get_or_insert_with(|| cube::capture(renderer, size, elements, BLACK)),
                false => plain.get_or_insert_with(|| cube::capture(renderer, size, without_cursor, BLACK)),
            };
            let Some(texture) = picture.as_ref() else {
                copy.frame.failed();
                continue;
            };
            if !fill(renderer, texture, &copy) {
                copy.frame.failed();
                continue;
            }
            copy.frame.flags(zwlr_screencopy_frame_v1::Flags::empty());
            if copy.with_damage {
                copy.frame.damage(0, 0, copy.crop.size.w as u32, copy.crop.size.h as u32);
            }
            let (seconds, nanos) = monotonic_now();
            copy.frame.ready((seconds >> 32) as u32, seconds as u32, nanos);
        }
    }
}

const BLACK: [f32; 4] = [0.0, 0.0, 0.0, 1.0];

fn fill(
    renderer: &mut GlesRenderer,
    texture: &smithay::backend::renderer::gles::GlesTexture,
    copy: &Copy,
) -> bool {
    copy_into(renderer, texture, copy.crop, &copy.buffer)
}

pub fn copy_into(
    renderer: &mut GlesRenderer,
    texture: &smithay::backend::renderer::gles::GlesTexture,
    crop: Rectangle<i32, Physical>,
    buffer: &WlBuffer,
) -> bool {
    let region: Rectangle<i32, Buffer> = Rectangle::new(
        Point::from((crop.loc.x, crop.loc.y)),
        Size::from((crop.size.w, crop.size.h)),
    );
    let Ok(mapping) = renderer.copy_texture(texture, region, Fourcc::Abgr8888) else {
        return false;
    };
    let Ok(pixels) = renderer.map_texture(&mapping) else {
        return false;
    };
    let width = crop.size.w as usize;
    let height = crop.size.h as usize;
    let written = smithay::wayland::shm::with_buffer_contents_mut(buffer, |start, length, shape| {
        let offset = shape.offset as usize;
        let stride = shape.stride as usize;
        if offset + stride * height > length {
            return false;
        }
        let target = unsafe { std::slice::from_raw_parts_mut(start.add(offset), stride * height) };
        rgba_rows_to_bgra(pixels, width, height, target, stride);
        true
    });
    written.unwrap_or(false)
}

pub fn monotonic_now() -> (u64, u32) {
    let mut now = libc::timespec { tv_sec: 0, tv_nsec: 0 };
    unsafe {
        libc::clock_gettime(libc::CLOCK_MONOTONIC, &mut now);
    }
    (now.tv_sec as u64, now.tv_nsec as u32)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_whole_screen_is_copied_when_no_region_is_asked_for() {
        let size = Size::from((1920, 1080));
        assert_eq!(physical_crop(None, size, 1.0), Rectangle::from_size(size));
    }

    #[test]
    fn a_region_is_scaled_and_kept_on_the_screen() {
        let size = Size::from((1920, 1080));
        let region = Rectangle::new(Point::from((100, 50)), Size::from((200, 100)));
        let crop = physical_crop(Some(region), size, 2.0);
        assert_eq!(crop, Rectangle::new(Point::from((200, 100)), Size::from((400, 200))));

        let outside = Rectangle::new(Point::from((1800, 1000)), Size::from((400, 400)));
        let cut = physical_crop(Some(outside), size, 1.0);
        assert_eq!(cut.size, Size::from((120, 80)));
    }

    #[test]
    fn only_a_buffer_of_the_offered_shape_is_taken() {
        let crop = Rectangle::from_size(Size::from((100, 50)));
        assert!(fits(100, 50, 400, wl_shm::Format::Argb8888, crop));
        assert!(fits(100, 50, 400, wl_shm::Format::Xrgb8888, crop));
        assert!(!fits(99, 50, 400, wl_shm::Format::Argb8888, crop));
        assert!(!fits(100, 50, 300, wl_shm::Format::Argb8888, crop));
        assert!(!fits(100, 50, 400, wl_shm::Format::Rgb565, crop));
    }

    #[test]
    fn red_and_blue_swap_places_for_the_client() {
        let source = [10, 20, 30, 255, 40, 50, 60, 128];
        let mut target = [0u8; 12];
        rgba_rows_to_bgra(&source, 1, 2, &mut target, 6);
        assert_eq!(&target[0..4], &[30, 20, 10, 255]);
        assert_eq!(&target[6..10], &[60, 50, 40, 128]);
    }
}
