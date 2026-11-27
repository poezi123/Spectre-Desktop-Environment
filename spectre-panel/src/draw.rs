use spectre_config::PanelPosition;
use spectre_text::{EllipsisSide, Label, TextRenderer};
use spectre_theme::{Color, Palette, Pattern, Theme};

use spectre_draw::{Canvas, PatternMask, Rect};
use crate::layout::{Item, Placed, CHIP_PADDING};

pub const LABEL_SIZE: f32 = 12.0;
pub const DATE_SIZE: f32 = 9.0;
pub const UNDERLINE: i32 = 2;

const LOGO_FILL: f32 = 0.78;

pub struct Frame<'a> {
    pub theme: &'a Theme,
    pub tray: &'a [crate::tray::Item],
    pub pointer: Option<(i32, i32)>,
    pub time: &'a str,
    pub date: &'a str,
    pub resources: &'a str,
    pub cpu: &'a str,
    pub memory: &'a str,
    pub mask: &'a PatternMask,
    pub color_phase: f32,
    pub position: PanelPosition,
    pub opacity: f32,
    pub scale: i32,
}

impl Frame<'_> {
    fn vertical(&self) -> bool {
        matches!(self.position, PanelPosition::Left | PanelPosition::Right)
    }

    fn size(&self, points: f32) -> f32 {
        points * self.scale as f32
    }

    fn px(&self, pixels: i32) -> i32 {
        pixels * self.scale
    }
}

pub fn draw(canvas: &mut Canvas, text: &mut TextRenderer, items: &[Placed], frame: &Frame<'_>) {
    let palette = &frame.theme.palette;
    let bounds = canvas.bounds();

    canvas.fill_pattern(bounds, frame.mask, palette.surface, &palette.accent, frame.color_phase);

    let line = frame.px(1);
    let hairline = match frame.position {
        PanelPosition::Bottom => Rect::new(0, 0, bounds.w, line),
        PanelPosition::Top => Rect::new(0, bounds.h - line, bounds.w, line),
        PanelPosition::Left => Rect::new(bounds.w - line, 0, line, bounds.h),
        PanelPosition::Right => Rect::new(0, 0, line, bounds.h),
    };
    canvas.fill_rect(hairline, palette.line);
    canvas.fade(frame.opacity);

    for placed in items {
        let hovered = frame
            .pointer
            .is_some_and(|(x, y)| placed.rect.contains(x, y) && placed.item.is_interactive());
        draw_item(canvas, text, placed, hovered, frame);
    }
}

pub fn panel_pattern(theme: &Theme) -> Pattern {
    theme.panel_pattern
}

fn draw_item(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    placed: &Placed,
    hovered: bool,
    frame: &Frame<'_>,
) {
    let palette = &frame.theme.palette;
    let rect = placed.rect;
    let label_size = frame.size(LABEL_SIZE);
    let date_size = frame.size(DATE_SIZE);
    let small_size = frame.size(DATE_SIZE + 1.0);
    let padding = frame.px(CHIP_PADDING);

    match &placed.item {
        Item::Launcher => {
            plate(canvas, rect, hovered, palette, frame.scale);
            spectre_mark(canvas, rect);
        }
        Item::Session => {
            plate(canvas, rect, hovered, palette, frame.scale);
            let color = if hovered { palette.danger_hover } else { palette.text_dim };
            power_icon(canvas, rect, color, frame.scale);
        }
        Item::Workspace { index, active, occupied } => {
            plate(canvas, rect, hovered, palette, frame.scale);
            let color = match (active, occupied) {
                (true, _) => palette.text,
                (false, true) => palette.text_dim,
                (false, false) => palette.text_muted,
            };
            centre_label(
                canvas,
                text,
                rect,
                &Label::new(&index.to_string()).size(label_size).color(color).bold(*active),
            );
            if *active {
                accent_underline(canvas, rect, palette, frame.scale);
            } else if *occupied {
                let dot_size = frame.px(2);
                let x = rect.x + rect.w / 2 - dot_size / 2;
                let y = rect.bottom() - frame.px(UNDERLINE) - dot_size;
                canvas.fill_rect(Rect::new(x, y, dot_size, dot_size), palette.text_muted);
            }
        }
        Item::Task { title, focused, minimized, .. } => {
            plate(canvas, rect, hovered, palette, frame.scale);
            let color = match (focused, minimized) {
                (true, _) => palette.text,
                (false, true) => palette.text_muted,
                (false, false) => palette.text_dim,
            };
            if frame.vertical() {
                let initial = initial_of(title);
                centre_label(
                    canvas,
                    text,
                    rect,
                    &Label::new(&initial).size(label_size).color(color).bold(*focused),
                );
            } else {
                let budget = (rect.w - padding).max(1) as u32;
                let label = Label::new(title)
                    .size(label_size)
                    .color(color)
                    .bold(*focused)
                    .max_width(budget)
                    .ellipsis(EllipsisSide::End);
                let image = text.rasterise(&label);
                let x = rect.x + padding / 2;
                let y = rect.y + (rect.h - image.height as i32) / 2;
                canvas.draw_image(x, y, &image);
            }
            if *focused {
                accent_underline(canvas, rect, palette, frame.scale);
            }
        }
        Item::Resources => {
            if frame.vertical() {
                stacked(
                    canvas,
                    text,
                    rect,
                    (frame.cpu, date_size, palette.text_dim),
                    (frame.memory, date_size, palette.text_muted),
                );
            } else {
                centre_label(
                    canvas,
                    text,
                    rect,
                    &Label::new(frame.resources)
                        .size(small_size)
                        .color(palette.text_dim)
                        .family(spectre_text::FontFamily::Monospace),
                );
            }
        }
        Item::Tray { index } => {
            let Some(item) = frame.tray.get(*index) else {
                return;
            };
            match item.icon.as_ref() {
                Some(icon) => {
                    let side = frame.px(crate::tray::ICON_SIZE as i32);
                    let image = crate::tray::scaled(icon, side as u32);
                    let x = rect.x + (rect.w - side) / 2;
                    let y = rect.y + (rect.h - side) / 2;
                    canvas.draw_image(x, y, &image);
                }
                None => {
                    let colour = match hovered {
                        true => palette.text,
                        false => palette.text_dim,
                    };
                    centre_label(
                        canvas,
                        text,
                        rect,
                        &Label::new(&item.letter).size(label_size).color(colour),
                    );
                }
            }
        }
        Item::Sound { percent, muted } => {
            let (percent, muted) = (*percent, *muted);
            let word = match muted {
                true => "off",
                false => "vol",
            };
            let label = Label::new(word)
                .size(date_size)
                .color(palette.text_muted)
                .family(spectre_text::FontFamily::Monospace);
            let image = text.rasterise(&label);
            let y = rect.y + (rect.h - image.height as i32) / 2;
            canvas.draw_image(rect.x + padding / 2, y, &image);

            let bar = crate::layout::sound_bar(rect, frame.scale);
            canvas.fill_rect(bar, palette.line);
            if !muted && percent > 0 {
                let filled = (bar.w * percent as i32 / 100).clamp(1, bar.w);
                for step in 0..filled {
                    let along = step as f32 / bar.w.max(1) as f32;
                    let slice = Rect::new(bar.x + step, bar.y, 1, bar.h);
                    canvas.fill_rect(slice, palette.accent.sample(along));
                }
            }
        }
        Item::Battery { percent, charging, low } => {
            let (percent, charging, low) = (*percent, *charging, *low);
            let word = match charging {
                true => format!("{percent}% +"),
                false => format!("{percent}%"),
            };
            let colour = match low {
                true => palette.accent.sample(0.0),
                false => palette.text_dim,
            };
            centre_label(
                canvas,
                text,
                rect,
                &Label::new(&word)
                    .size(small_size)
                    .color(colour)
                    .family(spectre_text::FontFamily::Monospace),
            );
        }
        Item::Network { look } => {
            plate(canvas, rect, hovered, palette, frame.scale);
            match look {
                crate::layout::NetLook::Wireless { signal } => {
                    signal_bars(canvas, rect, *signal, palette, frame.scale);
                }
                crate::layout::NetLook::Wired => {
                    let label = Label::new("lan")
                        .size(date_size)
                        .color(palette.text_dim)
                        .family(spectre_text::FontFamily::Monospace);
                    centre_label(canvas, text, rect, &label);
                }
                crate::layout::NetLook::Offline => {
                    let label = Label::new("net")
                        .size(date_size)
                        .color(palette.accent.sample(0.0))
                        .family(spectre_text::FontFamily::Monospace);
                    centre_label(canvas, text, rect, &label);
                }
            }
        }
        Item::Bluetooth { powered, connected } => {
            plate(canvas, rect, hovered, palette, frame.scale);
            let colour = match (*powered, *connected) {
                (true, true) => palette.text,
                (true, false) => palette.text_dim,
                (false, _) => palette.text_muted,
            };
            let label = Label::new("bt")
                .size(date_size)
                .color(colour)
                .family(spectre_text::FontFamily::Monospace);
            centre_label(canvas, text, rect, &label);
        }
        Item::Clock => {
            if frame.vertical() {
                let (hours, minutes) = frame.time.split_once(':').unwrap_or((frame.time, ""));
                stacked(
                    canvas,
                    text,
                    rect,
                    (hours, label_size, palette.text),
                    (minutes, label_size, palette.text_dim),
                );
                return;
            }
            let time = Label::new(frame.time)
                .size(label_size)
                .color(palette.text)
                .family(spectre_text::FontFamily::Monospace);
            let date = Label::new(frame.date)
                .size(date_size)
                .color(palette.text_muted)
                .family(spectre_text::FontFamily::Monospace);

            let time_image = text.rasterise(&time);
            let date_image = text.rasterise(&date);
            let total = time_image.height as i32 + date_image.height as i32;
            let mut y = rect.y + (rect.h - total) / 2;

            let x = rect.x + (rect.w - time_image.width as i32) / 2;
            canvas.draw_image(x, y, &time_image);
            y += time_image.height as i32;
            let x = rect.x + (rect.w - date_image.width as i32) / 2;
            canvas.draw_image(x, y, &date_image);
        }
    }
}

fn stacked(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    rect: Rect,
    top: (&str, f32, Color),
    bottom: (&str, f32, Color),
) {
    fn line<'a>(t: (&'a str, f32, Color)) -> Label<'a> {
        Label::new(t.0).size(t.1).color(t.2).family(spectre_text::FontFamily::Monospace)
    }
    let a = text.rasterise(&line(top));
    let b = text.rasterise(&line(bottom));
    let total = a.height as i32 + b.height as i32;
    let mut y = rect.y + (rect.h - total) / 2;
    canvas.draw_image(rect.x + (rect.w - a.width as i32) / 2, y, &a);
    y += a.height as i32;
    canvas.draw_image(rect.x + (rect.w - b.width as i32) / 2, y, &b);
}

fn initial_of(title: &str) -> String {
    let tail = title
        .rsplit(['\u{2014}', '\u{2013}', '|'])
        .map(str::trim)
        .find(|part| !part.is_empty())
        .unwrap_or(title);
    tail.chars()
        .find(|c| c.is_alphanumeric())
        .map(|c| c.to_uppercase().to_string())
        .unwrap_or_else(|| String::from("?"))
}

fn spectre_mark(canvas: &mut Canvas, rect: Rect) {
    let side = ((rect.w.min(rect.h) as f32) * LOGO_FILL).round().max(1.0) as u32;
    let image = spectre_draw::logo(side);
    if image.is_empty() {
        return;
    }
    let x = rect.x + (rect.w - image.width as i32) / 2;
    let y = rect.y + (rect.h - image.height as i32) / 2;
    canvas.draw_image(x, y, &image);
}

fn power_icon(canvas: &mut Canvas, rect: Rect, color: Color, scale: i32) {
    let size = rect.w.min(rect.h).clamp(8 * scale, 16 * scale);
    let cx = rect.x + rect.w / 2;
    let cy = rect.y + rect.h / 2;
    let radius = size / 2;

    let steps = (radius * 8).max(24);
    for i in 0..steps {
        let angle = std::f32::consts::TAU * i as f32 / steps as f32;
        let from_top = (angle - std::f32::consts::FRAC_PI_2 * 3.0).abs();
        if from_top < 0.45 {
            continue;
        }
        let x = cx + (angle.cos() * radius as f32).round() as i32;
        let y = cy + (angle.sin() * radius as f32).round() as i32;
        canvas.fill_rect(Rect::new(x, y, scale, scale), color);
    }

    canvas.fill_rect(Rect::new(cx, cy - radius - scale, scale, radius + scale), color);
}

fn signal_bars(canvas: &mut Canvas, rect: Rect, signal: u8, palette: &Palette, scale: i32) {
    let bars = 4;
    let width = 3 * scale;
    let gap = 2 * scale;
    let tallest = 12 * scale;
    let total = bars * width + (bars - 1) * gap;
    let left = rect.x + (rect.w - total) / 2;
    let bottom = rect.y + (rect.h + tallest) / 2;
    let lit = (signal as i32 * bars + 99) / 100;
    for bar in 0..bars {
        let height = tallest * (bar + 1) / bars;
        let x = left + bar * (width + gap);
        let colour = match bar < lit {
            true => palette.text,
            false => palette.line,
        };
        canvas.fill_rect(Rect::new(x, bottom - height, width, height), colour);
    }
}

fn plate(canvas: &mut Canvas, rect: Rect, hovered: bool, palette: &Palette, scale: i32) {
    if hovered {
        canvas.fill_rect(rect.inset(2 * scale), palette.overlay);
    }
}

fn accent_underline(canvas: &mut Canvas, rect: Rect, palette: &Palette, scale: i32) {
    let thickness = UNDERLINE * scale;
    let y = rect.bottom() - thickness;
    let steps = rect.w.clamp(1, 24);
    for i in 0..steps {
        let start = rect.x + (rect.w * i) / steps;
        let end = rect.x + (rect.w * (i + 1)) / steps;
        if end <= start {
            continue;
        }
        let t = if steps == 1 { 0.5 } else { i as f32 / (steps - 1) as f32 };
        canvas.fill_rect(Rect::new(start, y, end - start, thickness), palette.accent.sample(t));
    }
}

fn centre_label(canvas: &mut Canvas, text: &mut TextRenderer, rect: Rect, label: &Label<'_>) {
    let image = text.rasterise(label);
    let x = rect.x + (rect.w - image.width as i32) / 2;
    let y = rect.y + (rect.h - image.height as i32) / 2;
    canvas.draw_image(x, y, &image);
}

#[cfg(test)]
mod tests {
    use super::*;
    use spectre_theme::palette;

    fn frame<'a>(theme: &'a Theme, mask: &'a PatternMask) -> Frame<'a> {
        Frame {
            theme,
            pointer: None,
            time: "03:04",
            date: "01.09.26",
            resources: "CPU  4%  MEM 1.2G",
            cpu: "4%",
            memory: "1.2G",
            mask,
            color_phase: 0.0,
            position: PanelPosition::Bottom,
            opacity: 1.0,
            tray: &[],
            scale: 1,
        }
    }

    fn mask(theme: &Theme, width: i32, height: i32) -> PatternMask {
        let mut mask = PatternMask::new();
        mask.prepare(width, height, &panel_pattern(theme), 0.0, 1.0);
        mask
    }

    fn painted(canvas: &Canvas) -> usize {
        canvas.as_bytes().chunks_exact(4).filter(|p| p[3] != 0).count()
    }

    #[test]
    fn an_empty_panel_is_still_filled_and_opaque() {
        let theme = Theme::default();
        let mut canvas = Canvas::new(400, 32);
        let mask = mask(&theme, 400, 32);
        let mut text = TextRenderer::new();
        draw(&mut canvas, &mut text, &[], &frame(&theme, &mask));
        assert_eq!(painted(&canvas), 400 * 32, "every pixel must be opaque");
    }

    #[test]
    fn the_top_hairline_is_drawn() {
        let theme = Theme::default();
        let mut canvas = Canvas::new(40, 32);
        let mask = mask(&theme, 40, 32);
        let mut text = TextRenderer::new();
        draw(&mut canvas, &mut text, &[], &frame(&theme, &mask));
        let top = &canvas.as_bytes()[0..4];
        let below = &canvas.as_bytes()[(40 * 4 * 4)..(40 * 4 * 4 + 4)];
        assert_ne!(top, below, "the separator must be distinguishable from the panel");
    }

    #[test]
    fn the_active_workspace_gets_an_accent_underline() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let rect = Rect::new(0, 0, 26, 32);

        let mut active = Canvas::new(26, 32);
        let mask = mask(&theme, 26, 32);
        active.clear(palette::SURFACE);
        draw_item(
            &mut active,
            &mut text,
            &Placed { item: Item::Workspace { index: 1, active: true, occupied: true }, rect },
            false,
            &frame(&theme, &mask),
        );

        let mut inactive = Canvas::new(26, 32);
        inactive.clear(palette::SURFACE);
        draw_item(
            &mut inactive,
            &mut text,
            &Placed { item: Item::Workspace { index: 1, active: false, occupied: true }, rect },
            false,
            &frame(&theme, &mask),
        );

        let bottom_row = |c: &Canvas| -> Vec<u8> {
            let start = ((32 - 1) * 26 * 4) as usize;
            c.as_bytes()[start..start + 26 * 4].to_vec()
        };
        assert_ne!(bottom_row(&active), bottom_row(&inactive));
    }

    #[test]
    fn the_launcher_button_carries_the_spectre_mark() {
        let theme = Theme::default();
        let mut canvas = Canvas::new(120, 32);
        let mask = mask(&theme, 120, 32);
        let mut text = TextRenderer::new();
        let rect = Rect::new(4, 1, 30, 30);
        let items = [Placed { item: Item::Launcher, rect }];
        draw(&mut canvas, &mut text, &items, &frame(&theme, &mask));

        let bytes = canvas.as_bytes();
        let at = |x: i32, y: i32| {
            let i = (y as usize * 120 + x as usize) * 4;
            bytes[i] as u32 + bytes[i + 1] as u32 + bytes[i + 2] as u32
        };
        let background = at(rect.right() + 20, 16);
        let lit = (rect.y..rect.bottom())
            .flat_map(|y| (rect.x..rect.right()).map(move |x| (x, y)))
            .filter(|&(x, y)| at(x, y) > background + 40)
            .count();
        assert!(lit > 40, "the mark barely showed: {lit} lit pixels");
    }

    #[test]
    fn hovering_lights_an_item_up() {
        let theme = Theme::default();
        let mut text = TextRenderer::new();
        let rect = Rect::new(0, 0, 30, 32);
        let placed = Placed { item: Item::Launcher, rect };

        let mut plain = Canvas::new(30, 32);
        let mask = mask(&theme, 30, 32);
        plain.clear(palette::SURFACE);
        draw_item(&mut plain, &mut text, &placed, false, &frame(&theme, &mask));

        let mut lit = Canvas::new(30, 32);
        lit.clear(palette::SURFACE);
        draw_item(&mut lit, &mut text, &placed, true, &frame(&theme, &mask));

        assert_ne!(plain.as_bytes(), lit.as_bytes());
    }

    #[test]
    fn a_window_is_named_by_its_application_not_by_its_document() {
        assert_eq!(initial_of("~ : fish \u{2014} Konsole"), "K");
        assert_eq!(initial_of("spectre.rs \u{2014} Visual Studio Code"), "V");
        assert_eq!(initial_of("Firefox"), "F");
        assert_eq!(initial_of(""), "?");
        assert_eq!(initial_of("\u{2014}"), "?");
    }

    #[test]
    fn a_panel_on_its_side_stacks_its_widgets_and_still_paints() {
        let theme = Theme::default();
        let (w, h) = (32, 400);
        let mask = mask(&theme, w, h);
        let mut canvas = Canvas::new(w, h);
        let mut text = TextRenderer::new();
        let desktop = spectre_ipc::Desktop {
            workspaces: vec![spectre_ipc::Workspace { index: 1, active: true, windows: 1 }],
            windows: vec![spectre_ipc::Window {
                id: 1,
                title: "Konsole".into(),
                app_id: "org.kde.konsole".into(),
                workspace: 1,
                focused: true,
                minimized: false,
                fullscreen: false,
                output: String::new(),
            }],
            ..Default::default()
        };

        let items = crate::layout::layout_vertical(w, h, &desktop, true);
        let side = Frame { position: PanelPosition::Left, ..frame(&theme, &mask) };
        draw(&mut canvas, &mut text, &items, &side);
        assert!(painted(&canvas) > 0, "a vertical panel must draw something");
    }

    #[test]
    fn drawing_never_writes_outside_the_canvas() {
        let theme = Theme::default();
        let mut canvas = Canvas::new(20, 32);
        let mask = mask(&theme, 20, 32);
        let mut text = TextRenderer::new();
        let items = [
            Placed { item: Item::Launcher, rect: Rect::new(-40, 0, 30, 32) },
            Placed { item: Item::Clock, rect: Rect::new(500, 0, 60, 32) },
        ];
        draw(&mut canvas, &mut text, &items, &frame(&theme, &mask));
        assert_eq!(canvas.as_bytes().len(), 20 * 32 * 4);
    }
}
