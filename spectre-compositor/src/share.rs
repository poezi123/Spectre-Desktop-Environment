use smithay::backend::input::ButtonState;
use smithay::backend::renderer::element::Kind;
use smithay::backend::renderer::gles::GlesRenderer;
use smithay::output::Output;
use smithay::utils::{Logical, Physical, Point, Rectangle, Size};
use spectre_ipc::Event;

use crate::render::{RenderCache, Slot};
use crate::render::WorkspaceElement;
use crate::state::Spectre;

const BTN_LEFT: u32 = 0x110;
const EDGE: i32 = 4;

pub fn edges(screen: Size<i32, Logical>) -> [Rectangle<i32, Logical>; 4] {
    let (w, h) = (screen.w, screen.h);
    [
        Rectangle::new(Point::from((0, 0)), Size::from((w, EDGE))),
        Rectangle::new(Point::from((0, h - EDGE)), Size::from((w, EDGE))),
        Rectangle::new(Point::from((0, 0)), Size::from((EDGE, h))),
        Rectangle::new(Point::from((w - EDGE, 0)), Size::from((EDGE, h))),
    ]
}

pub enum Choice {
    Screen(Rectangle<i32, Logical>),
    Window(Rectangle<i32, Logical>),
}

impl Spectre {
    pub fn start_share_pick(&mut self, peer: u64) {
        let outputs = self.outputs();
        let no_windows = self.toplevels.is_empty();
        if outputs.len() == 1 && no_windows {
            let only = outputs[0].name();
            self.answer_share_pick(peer, Some(only), None);
            return;
        }
        if let Some(waiting) = self.share_pick.take() {
            self.answer_share_pick(waiting, None, None);
        }
        self.share_pick = Some(peer);
        self.mark_dirty();
    }

    pub fn finish_share_pick(&mut self, screen: Option<String>, window: Option<String>) {
        let Some(peer) = self.share_pick.take() else {
            return;
        };
        self.answer_share_pick(peer, screen, window);
        self.mark_dirty();
    }

    pub fn forget_share_pick(&mut self, peer: u64) {
        if self.share_pick == Some(peer) {
            self.share_pick = None;
            self.mark_dirty();
        }
    }

    fn answer_share_pick(&mut self, peer: u64, screen: Option<String>, window: Option<String>) {
        tracing::info!(?screen, ?window, "something was chosen for sharing");
        self.send_ipc(peer, &Event::Picked { screen, window });
    }

    pub fn share_pick_button(&mut self, button: u32, state: ButtonState) {
        if state != ButtonState::Pressed {
            return;
        }
        if button != BTN_LEFT {
            self.finish_share_pick(None, None);
            return;
        }
        let mut window = None;
        if let Some(under) = self.window_under_pointer() {
            window = self.toplevel_identifier(&under);
        }
        let screen = self.active_output().map(|output| output.name());
        self.finish_share_pick(screen, window);
    }

    pub fn share_choice(&self, output: &Output) -> Option<Choice> {
        let screen = self.workspaces.output_geometry(output)?;
        if self.active_output().as_ref() != Some(output) {
            return None;
        }
        let Some(window) = self.window_under_pointer() else {
            return Some(Choice::Screen(Rectangle::from_size(screen.size)));
        };
        let Some(location) = self.workspaces.active().element_location(&window) else {
            return Some(Choice::Screen(Rectangle::from_size(screen.size)));
        };
        let size = window.geometry().size;
        let on_screen = Rectangle::new(location - screen.loc, size);
        Some(Choice::Window(on_screen))
    }
}

pub fn share_pick_elements(
    state: &Spectre,
    output: &Output,
    renderer: &mut GlesRenderer,
    cache: &mut RenderCache,
    scale: f64,
) -> Vec<WorkspaceElement> {
    let mut elements = Vec::new();
    if state.share_pick.is_none() {
        return elements;
    }
    let Some(screen) = state.workspaces.output_geometry(output) else {
        return elements;
    };
    let palette = &state.config.theme.palette;
    let whole = Rectangle::from_size(screen.size);

    let Some(choice) = state.share_choice(output) else {
        let physical: Rectangle<i32, Physical> = whole.to_physical_precise_round(scale);
        let shade = [0.0, 0.0, 0.0, 0.55];
        elements.push(WorkspaceElement::Solid(cache.solid(Slot::Share(0), physical, shade, Kind::Unspecified)));
        return elements;
    };
    let (framed, title) = match choice {
        Choice::Screen(area) => (area, "Click to share this screen"),
        Choice::Window(area) => (area, "Click to share this window"),
    };

    let mut text = state.text.borrow_mut();
    let lines = [(title, 18.0, palette.text), ("Esc cancels", 12.0, palette.text_dim)];
    let mut y = screen.size.h / 2 - 24;
    for (words, size, colour) in lines {
        let label = spectre_text::Label::new(words).size(size).color(colour);
        let measured = text.measure(&label);
        let at = Point::from(((screen.size.w - measured.w) / 2, y));
        if let Some(element) = text.element(renderer, &label, at, scale, 1.0) {
            elements.push(WorkspaceElement::Text(element));
        }
        y += measured.h + 8;
    }

    let accent = palette.accent.sample(0.5).to_premultiplied();
    for (index, edge) in edges(framed.size).into_iter().enumerate() {
        let moved = Rectangle::new(edge.loc + framed.loc, edge.size);
        let physical: Rectangle<i32, Physical> = moved.to_physical_precise_round(scale);
        let slot = Slot::Share(1 + index as u8);
        elements.push(WorkspaceElement::Solid(cache.solid(slot, physical, accent, Kind::Unspecified)));
    }
    let card = Rectangle::new(
        Point::from((screen.size.w / 2 - 170, screen.size.h / 2 - 44)),
        Size::from((340, 88)),
    );
    let physical: Rectangle<i32, Physical> = card.to_physical_precise_round(scale);
    let back = palette.elevated.alpha(0.95).to_premultiplied();
    elements.push(WorkspaceElement::Solid(cache.solid(Slot::Share(5), physical, back, Kind::Unspecified)));
    elements
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_frame_hugs_the_screen_on_all_four_sides() {
        let sides = edges(Size::from((1920, 1080)));
        assert_eq!(sides[0].loc, Point::from((0, 0)));
        assert_eq!(sides[1].loc.y + sides[1].size.h, 1080);
        assert_eq!(sides[3].loc.x + sides[3].size.w, 1920);
        for side in sides {
            assert!(side.size.w == EDGE || side.size.h == EDGE);
        }
    }
}
