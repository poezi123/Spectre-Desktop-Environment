use spectre_draw::{Canvas, Rect};
use spectre_text::{Image, Label, TextRenderer};
use spectre_theme::Theme;
use zbus::zvariant::Value;

pub const ROW_HEIGHT: i32 = 26;
pub const SEPARATOR_HEIGHT: i32 = 9;
pub const PADDING: i32 = 4;
pub const TEXT_LEFT: i32 = 28;
pub const ARROW_ROOM: i32 = 24;
pub const MIN_WIDTH: i32 = 160;
pub const MAX_WIDTH: i32 = 420;
pub const TEXT_SIZE: f32 = 12.0;
pub const ICON_SIZE: i32 = 16;
pub const ICON_LOADED: u32 = 32;

pub const LOCK: i32 = 1;
pub const LOG_OUT: i32 = 2;
pub const SLEEP: i32 = 3;
pub const RESTART: i32 = 4;
pub const SHUT_DOWN: i32 = 5;

const ARROW: &str = "\u{203a}";
const CHECK: &str = "\u{2713}";
const DOT: &str = "\u{2022}";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    None,
    Check(bool),
    Radio(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub id: i32,
    pub label: String,
    pub enabled: bool,
    pub visible: bool,
    pub separator: bool,
    pub mark: Mark,
    pub submenu: bool,
    pub children: Vec<Entry>,
    pub icon_name: String,
    pub icon_data: Vec<u8>,
    pub icon: Option<Image>,
}

impl Entry {
    pub fn new(id: i32) -> Self {
        Self {
            id,
            label: String::new(),
            enabled: true,
            visible: true,
            separator: false,
            mark: Mark::None,
            submenu: false,
            children: Vec::new(),
            icon_name: String::new(),
            icon_data: Vec::new(),
            icon: None,
        }
    }

    pub fn opens_more(&self) -> bool {
        self.submenu || !self.children.is_empty()
    }

    pub fn can_be_picked(&self) -> bool {
        !self.separator && self.enabled
    }
}

pub fn session_entries() -> Vec<Entry> {
    let choices = [
        (LOCK, "Lock", "system-lock-screen"),
        (LOG_OUT, "Log out", "system-log-out"),
        (0, "", ""),
        (SLEEP, "Sleep", "system-suspend"),
        (RESTART, "Restart", "system-reboot"),
        (SHUT_DOWN, "Shut down", "system-shutdown"),
    ];
    let mut entries = Vec::new();
    for (id, label, icon) in choices {
        let mut entry = Entry::new(id);
        entry.label = label.to_owned();
        entry.icon_name = icon.to_owned();
        entry.separator = id == 0;
        entries.push(entry);
    }
    entries
}

pub fn without_mnemonic(label: &str) -> String {
    let mut out = String::new();
    let mut letters = label.chars().peekable();
    while let Some(letter) = letters.next() {
        if letter != '_' {
            out.push(letter);
            continue;
        }
        if letters.peek() == Some(&'_') {
            out.push('_');
            letters.next();
        }
    }
    out
}

fn inside<'a, 'v>(value: &'a Value<'v>) -> &'a Value<'v> {
    let mut value = value;
    while let Value::Value(inner) = value {
        value = inner;
    }
    value
}

pub fn entry_from(value: &Value<'_>) -> Option<Entry> {
    let Value::Structure(node) = inside(value) else {
        return None;
    };
    let fields = node.fields();
    let Some(Value::I32(id)) = fields.first() else {
        return None;
    };
    let mut entry = Entry::new(*id);
    if let Some(Value::Dict(properties)) = fields.get(1) {
        let mut toggle = String::new();
        let mut state = 0;
        for (key, value) in properties.iter() {
            let Value::Str(key) = inside(key) else {
                continue;
            };
            match (key.as_str(), inside(value)) {
                ("label", Value::Str(text)) => entry.label = without_mnemonic(text.as_str()),
                ("enabled", Value::Bool(on)) => entry.enabled = *on,
                ("visible", Value::Bool(on)) => entry.visible = *on,
                ("type", Value::Str(kind)) => entry.separator = kind.as_str() == "separator",
                ("toggle-type", Value::Str(kind)) => toggle = kind.to_string(),
                ("toggle-state", Value::I32(value)) => state = *value,
                ("children-display", Value::Str(kind)) => {
                    entry.submenu = kind.as_str() == "submenu";
                }
                ("icon-name", Value::Str(name)) => entry.icon_name = name.to_string(),
                ("icon-data", Value::Array(bytes)) => entry.icon_data = bytes_of(bytes.inner()),
                _ => {}
            }
        }
        entry.mark = match toggle.as_str() {
            "checkmark" => Mark::Check(state == 1),
            "radio" => Mark::Radio(state == 1),
            _ => Mark::None,
        };
    }
    if let Some(Value::Array(children)) = fields.get(2) {
        entry.children = entries_from(children.inner());
    }
    Some(entry)
}

fn bytes_of(values: &[Value<'_>]) -> Vec<u8> {
    let mut bytes = Vec::new();
    for value in values {
        if let Value::U8(byte) = value {
            bytes.push(*byte);
        }
    }
    bytes
}

pub fn next_row(rows: &[Entry], from: Option<usize>, step: i32) -> Option<usize> {
    let count = rows.len() as i32;
    if count == 0 {
        return None;
    }
    let mut at = match from {
        Some(index) => index as i32,
        None if step > 0 => -1,
        None => count,
    };
    for _ in 0..count {
        at = (at + step).rem_euclid(count);
        if rows[at as usize].can_be_picked() {
            return Some(at as usize);
        }
    }
    None
}

pub fn entries_from(values: &[Value<'_>]) -> Vec<Entry> {
    let mut entries = Vec::new();
    for value in values {
        if let Some(entry) = entry_from(value) {
            entries.push(entry);
        }
    }
    entries
}

pub fn shown(entries: &[Entry]) -> Vec<Entry> {
    let mut rows: Vec<Entry> = Vec::new();
    for entry in entries {
        if !entry.visible {
            continue;
        }
        if entry.separator {
            let after_a_row = rows.last().is_some_and(|last| !last.separator);
            if after_a_row {
                rows.push(entry.clone());
            }
            continue;
        }
        rows.push(entry.clone());
    }
    if rows.last().is_some_and(|last| last.separator) {
        rows.pop();
    }
    rows
}

pub fn row_rects(rows: &[Entry], width: i32, scale: i32) -> Vec<Rect> {
    let mut rects = Vec::new();
    let mut y = PADDING * scale;
    for row in rows {
        let height = match row.separator {
            true => SEPARATOR_HEIGHT * scale,
            false => ROW_HEIGHT * scale,
        };
        rects.push(Rect::new(PADDING * scale, y, width - 2 * PADDING * scale, height));
        y += height;
    }
    rects
}

pub fn height_of(rows: &[Entry], scale: i32) -> i32 {
    let mut height = 2 * PADDING;
    for row in rows {
        height += match row.separator {
            true => SEPARATOR_HEIGHT,
            false => ROW_HEIGHT,
        };
    }
    height * scale
}

pub fn width_of(rows: &[Entry], text: &mut TextRenderer) -> i32 {
    let mut widest = 0;
    for row in rows {
        let label = Label::new(&row.label).size(TEXT_SIZE);
        widest = widest.max(text.measure(&label).0 as i32);
    }
    let width = TEXT_LEFT + widest + ARROW_ROOM + 2 * PADDING;
    width.clamp(MIN_WIDTH, MAX_WIDTH)
}

pub fn row_at(rows: &[Entry], width: i32, scale: i32, x: i32, y: i32) -> Option<usize> {
    let rects = row_rects(rows, width, scale);
    for (index, rect) in rects.iter().enumerate() {
        if !rect.contains(x, y) {
            continue;
        }
        if !rows[index].can_be_picked() {
            return None;
        }
        return Some(index);
    }
    None
}

pub fn draw(
    canvas: &mut Canvas,
    text: &mut TextRenderer,
    rows: &[Entry],
    hovered: Option<usize>,
    theme: &Theme,
    scale: i32,
) {
    let palette = &theme.palette;
    let bounds = canvas.bounds();
    canvas.clear(palette.border);
    canvas.fill_rect(bounds.inset(scale.max(1)), palette.elevated);

    let rects = row_rects(rows, canvas.width(), scale);
    for (index, row) in rows.iter().enumerate() {
        let rect = rects[index];
        if row.separator {
            let line = Rect::new(rect.x + 8 * scale, rect.y + rect.h / 2, rect.w - 16 * scale, scale);
            canvas.fill_rect(line, palette.line);
            continue;
        }
        let lit = hovered == Some(index);
        if lit {
            canvas.fill_rect(rect, palette.overlay);
            let bar = Rect::new(rect.x, rect.y + 4 * scale, 2 * scale, rect.h - 8 * scale);
            canvas.fill_rect(bar, palette.accent.sample(0.5));
        }
        let color = match (row.enabled, lit) {
            (false, _) => palette.text_muted,
            (true, true) => palette.text,
            (true, false) => palette.text_dim,
        };

        let mark = match row.mark {
            Mark::Check(true) => CHECK,
            Mark::Radio(true) => DOT,
            _ => "",
        };
        if !mark.is_empty() {
            let image = text.rasterise(&Label::new(mark).size(TEXT_SIZE * scale as f32).color(color));
            let y = rect.y + (rect.h - image.height as i32) / 2;
            canvas.draw_image(rect.x + 9 * scale, y, &image);
        } else if let Some(icon) = row.icon.as_ref() {
            let size = ICON_SIZE * scale;
            let image = crate::tray::scaled(icon, size as u32);
            let y = rect.y + (rect.h - size) / 2;
            canvas.draw_image(rect.x + 4 * scale, y, &image);
        }

        let label = Label::new(&row.label).size(TEXT_SIZE * scale as f32).color(color);
        let image = text.rasterise(&label);
        let y = rect.y + (rect.h - image.height as i32) / 2;
        canvas.draw_image(rect.x + (TEXT_LEFT - PADDING) * scale, y, &image);

        if row.opens_more() {
            let arrow = Label::new(ARROW).size(TEXT_SIZE * 1.3 * scale as f32).color(color);
            let image = text.rasterise(&arrow);
            let y = rect.y + (rect.h - image.height as i32) / 2;
            canvas.draw_image(rect.right() - 10 * scale - image.width as i32, y, &image);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zbus::zvariant::{Array, Dict, Signature, StructureBuilder};

    fn node<'a>(id: i32, pairs: &[(&'a str, Value<'a>)], children: Vec<Value<'a>>) -> Value<'a> {
        let mut properties = Dict::new(&Signature::Str, &Signature::Variant);
        for (key, value) in pairs {
            properties.append(Value::from(*key), Value::Value(Box::new(value.clone()))).unwrap();
        }
        let mut list = Array::new(&Signature::Variant);
        for child in children {
            list.append(Value::Value(Box::new(child))).unwrap();
        }
        let structure = StructureBuilder::new()
            .append_field(Value::I32(id))
            .append_field(Value::Dict(properties))
            .append_field(Value::Array(list))
            .build()
            .unwrap();
        Value::Structure(structure)
    }

    fn row(id: i32, label: &str) -> Entry {
        let mut entry = Entry::new(id);
        entry.label = label.to_owned();
        entry
    }

    fn separator(id: i32) -> Entry {
        let mut entry = Entry::new(id);
        entry.separator = true;
        entry
    }

    #[test]
    fn underscores_that_mark_a_shortcut_disappear() {
        assert_eq!(without_mnemonic("_Quit"), "Quit");
        assert_eq!(without_mnemonic("Save __as"), "Save _as");
        assert_eq!(without_mnemonic("Plain"), "Plain");
    }

    #[test]
    fn a_layout_from_dbus_becomes_entries() {
        let quit = node(3, &[("label", Value::from("_Quit"))], Vec::new());
        let muted = node(
            4,
            &[
                ("label", Value::from("Mute")),
                ("toggle-type", Value::from("checkmark")),
                ("toggle-state", Value::I32(1)),
            ],
            Vec::new(),
        );
        let gone = node(5, &[("visible", Value::Bool(false))], Vec::new());
        let more = node(
            6,
            &[("label", Value::from("More")), ("children-display", Value::from("submenu"))],
            vec![node(7, &[("label", Value::from("Inside"))], Vec::new())],
        );
        let root = node(0, &[], vec![quit, muted, gone, more]);

        let entry = entry_from(&root).expect("a root");
        assert_eq!(entry.children.len(), 4);
        assert_eq!(entry.children[0].label, "Quit");
        assert_eq!(entry.children[1].mark, Mark::Check(true));
        assert!(!entry.children[2].visible);
        assert!(entry.children[3].opens_more());
        assert_eq!(entry.children[3].children[0].label, "Inside");
    }

    #[test]
    fn a_disabled_entry_keeps_its_flag() {
        let off = node(1, &[("label", Value::from("Off")), ("enabled", Value::Bool(false))], Vec::new());
        assert!(!entry_from(&off).unwrap().enabled);
    }

    #[test]
    fn hidden_rows_and_stray_separators_are_left_out() {
        let mut hidden = row(2, "Hidden");
        hidden.visible = false;
        let entries = vec![separator(1), row(2, "A"), separator(3), separator(4), hidden, row(5, "B"), separator(6)];
        let rows = shown(&entries);
        let labels: Vec<&str> = rows.iter().map(|r| r.label.as_str()).collect();
        assert_eq!(labels, vec!["A", "", "B"]);
        assert!(rows[1].separator);
    }

    #[test]
    fn the_icon_of_an_entry_is_read() {
        let bytes = Value::Array(Array::from(vec![1u8, 2, 3]));
        let named = node(1, &[("icon-name", Value::from("edit-copy")), ("icon-data", bytes)], Vec::new());
        let entry = entry_from(&named).unwrap();
        assert_eq!(entry.icon_name, "edit-copy");
        assert_eq!(entry.icon_data, vec![1, 2, 3]);
    }

    #[test]
    fn the_keys_step_over_what_cannot_be_picked() {
        let mut off = row(3, "Off");
        off.enabled = false;
        let rows = vec![row(1, "A"), separator(2), off, row(4, "B")];
        assert_eq!(next_row(&rows, None, 1), Some(0));
        assert_eq!(next_row(&rows, None, -1), Some(3));
        assert_eq!(next_row(&rows, Some(0), 1), Some(3));
        assert_eq!(next_row(&rows, Some(3), 1), Some(0));
        assert_eq!(next_row(&rows, Some(0), -1), Some(3));
        assert_eq!(next_row(&[separator(1)], None, 1), None);
        assert_eq!(next_row(&[], None, 1), None);
    }

    #[test]
    fn rows_stack_from_the_top_and_the_height_adds_up() {
        let rows = vec![row(1, "A"), separator(2), row(3, "B")];
        let rects = row_rects(&rows, 200, 1);
        assert_eq!(rects[0].y, PADDING);
        assert_eq!(rects[1].y, PADDING + ROW_HEIGHT);
        assert_eq!(rects[2].y, PADDING + ROW_HEIGHT + SEPARATOR_HEIGHT);
        assert_eq!(height_of(&rows, 1), rects[2].bottom() + PADDING);
    }

    #[test]
    fn only_enabled_rows_can_be_picked() {
        let mut off = row(3, "Off");
        off.enabled = false;
        let rows = vec![row(1, "A"), separator(2), off];
        let y_of_a = PADDING + 5;
        assert_eq!(row_at(&rows, 200, 1, 20, y_of_a), Some(0));
        assert_eq!(row_at(&rows, 200, 1, 20, PADDING + ROW_HEIGHT + 2), None);
        assert_eq!(row_at(&rows, 200, 1, 20, PADDING + ROW_HEIGHT + SEPARATOR_HEIGHT + 5), None);
        assert_eq!(row_at(&rows, 200, 1, 20, 1000), None);
    }
}
