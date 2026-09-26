use std::time::{Duration, Instant};

use smithay::utils::{Logical, Rectangle, Size};

pub const SHOWN: Duration = Duration::from_millis(1500);
pub const FADE: Duration = Duration::from_millis(300);

pub const WIDTH: i32 = 280;
pub const HEIGHT: i32 = 64;
pub const INSET: i32 = 16;
pub const TRACK_HEIGHT: i32 = 6;
pub const FROM_BOTTOM: i32 = 110;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum What {
    Volume,
    Brightness,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Osd {
    pub what: What,
    pub percent: u8,
    pub muted: bool,
    pub shown: Instant,
}

pub struct Boxes {
    pub card: Rectangle<i32, Logical>,
    pub track: Rectangle<i32, Logical>,
    pub fill: Rectangle<i32, Logical>,
}

impl Osd {
    pub fn new(what: What, percent: u8, muted: bool) -> Self {
        Self { what, percent: percent.min(100), muted, shown: Instant::now() }
    }

    pub fn title(&self) -> &'static str {
        match (self.what, self.muted) {
            (What::Volume, true) => "Muted",
            (What::Volume, false) => "Volume",
            (What::Brightness, _) => "Brightness",
        }
    }

    pub fn amount(&self) -> String {
        format!("{}%", self.percent)
    }

    pub fn is_over(&self, now: Instant) -> bool {
        now.duration_since(self.shown) >= SHOWN
    }

    pub fn alpha(&self, now: Instant) -> f32 {
        let gone = now.duration_since(self.shown);
        if gone >= SHOWN {
            return 0.0;
        }
        let fade_from = SHOWN - FADE;
        if gone <= fade_from {
            return 1.0;
        }
        let left = (SHOWN - gone).as_secs_f32() / FADE.as_secs_f32();
        left.clamp(0.0, 1.0)
    }

    pub fn boxes(&self, screen: Size<i32, Logical>) -> Boxes {
        let width = WIDTH.min(screen.w - 2 * INSET).max(INSET * 4);
        let x = (screen.w - width) / 2;
        let y = (screen.h - FROM_BOTTOM - HEIGHT).max(0);
        let card = Rectangle::new((x, y).into(), (width, HEIGHT).into());

        let track_width = width - 2 * INSET;
        let track_y = y + HEIGHT - INSET - TRACK_HEIGHT;
        let track = Rectangle::new((x + INSET, track_y).into(), (track_width, TRACK_HEIGHT).into());

        let mut filled = track_width * self.percent as i32 / 100;
        if self.muted {
            filled = 0;
        }
        let fill = Rectangle::new(track.loc, (filled, TRACK_HEIGHT).into());
        Boxes { card, track, fill }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_title_says_what_changed() {
        assert_eq!(Osd::new(What::Volume, 40, false).title(), "Volume");
        assert_eq!(Osd::new(What::Volume, 40, true).title(), "Muted");
        assert_eq!(Osd::new(What::Brightness, 40, false).title(), "Brightness");
        assert_eq!(Osd::new(What::Brightness, 250, false).amount(), "100%");
    }

    #[test]
    fn it_stays_then_fades_then_is_gone() {
        let osd = Osd::new(What::Volume, 50, false);
        let start = osd.shown;
        assert_eq!(osd.alpha(start), 1.0);
        assert_eq!(osd.alpha(start + SHOWN - FADE), 1.0);
        let halfway = osd.alpha(start + SHOWN - FADE / 2);
        assert!(halfway > 0.4 && halfway < 0.6, "halfway was {halfway}");
        assert_eq!(osd.alpha(start + SHOWN), 0.0);
        assert!(osd.is_over(start + SHOWN));
        assert!(!osd.is_over(start));
    }

    #[test]
    fn the_card_sits_low_in_the_middle_and_the_bar_fills_by_percent() {
        let osd = Osd::new(What::Volume, 50, false);
        let boxes = osd.boxes(Size::from((1920, 1080)));
        assert_eq!(boxes.card.loc.x + boxes.card.size.w / 2, 960);
        assert_eq!(boxes.card.loc.y + boxes.card.size.h, 1080 - FROM_BOTTOM);
        assert_eq!(boxes.fill.size.w, boxes.track.size.w / 2);
        assert!(boxes.track.loc.x >= boxes.card.loc.x);
        assert!(boxes.track.loc.y + TRACK_HEIGHT <= boxes.card.loc.y + boxes.card.size.h);
    }

    #[test]
    fn muted_sound_shows_an_empty_bar() {
        let osd = Osd::new(What::Volume, 80, true);
        assert_eq!(osd.boxes(Size::from((1920, 1080))).fill.size.w, 0);
    }

    #[test]
    fn a_tiny_screen_still_gets_a_card_inside_it() {
        let osd = Osd::new(What::Volume, 80, false);
        let boxes = osd.boxes(Size::from((200, 100)));
        assert!(boxes.card.loc.x >= 0);
        assert!(boxes.card.loc.x + boxes.card.size.w <= 200);
        assert!(boxes.card.loc.y >= 0);
    }
}
