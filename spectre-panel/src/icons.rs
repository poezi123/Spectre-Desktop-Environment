use std::collections::HashMap;
use std::path::{Path, PathBuf};

use spectre_text::Image;

const SEARCH_DEPTH: u32 = 3;

pub struct Icons {
    themes: Vec<PathBuf>,
    found: HashMap<String, Option<PathBuf>>,
}

impl Icons {
    pub fn new() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let mut names = Vec::new();
        if let Some(name) = theme_name(&home) {
            names.push(name);
        }
        let mut index = 0;
        while index < names.len() && index < 8 {
            let name = names[index].clone();
            for directory in theme_directories(&home, &name) {
                let text = std::fs::read_to_string(directory.join("index.theme")).unwrap_or_default();
                for parent in inherits(&text) {
                    if !names.contains(&parent) {
                        names.push(parent);
                    }
                }
            }
            index += 1;
        }
        if !names.iter().any(|name| name == "hicolor") {
            names.push(String::from("hicolor"));
        }

        let mut themes = Vec::new();
        for name in &names {
            themes.extend(theme_directories(&home, name));
        }
        themes.push(PathBuf::from("/usr/share/pixmaps"));
        tracing::debug!(?names, "looking for tray symbols in these icon themes");
        Self { themes, found: HashMap::new() }
    }

    pub fn image(&mut self, name: &str, own_folder: Option<&Path>, size: u32) -> Option<Image> {
        if name.is_empty() {
            return None;
        }
        let path = self.path(name, own_folder)?;
        load(&path, size)
    }

    fn path(&mut self, name: &str, own_folder: Option<&Path>) -> Option<PathBuf> {
        let named = Path::new(name);
        if named.is_absolute() && named.is_file() {
            return Some(named.to_path_buf());
        }
        let key = format!("{}|{}", name, own_folder.map(|p| p.display().to_string()).unwrap_or_default());
        if let Some(known) = self.found.get(&key) {
            return known.clone();
        }

        let mut places: Vec<PathBuf> = Vec::new();
        if let Some(folder) = own_folder {
            places.push(folder.to_path_buf());
        }
        places.extend(self.themes.iter().cloned());

        let mut result = None;
        for place in places {
            let candidates = search(&place, name, SEARCH_DEPTH);
            if let Some(best) = pick(&candidates, 22) {
                result = Some(best);
                break;
            }
        }
        self.found.insert(key, result.clone());
        result
    }
}

fn theme_directories(home: &Path, name: &str) -> Vec<PathBuf> {
    let places = [
        home.join(".local/share/icons").join(name),
        home.join(".icons").join(name),
        PathBuf::from("/usr/share/icons").join(name),
    ];
    places.into_iter().filter(|place| place.is_dir()).collect()
}

pub fn theme_name(home: &Path) -> Option<String> {
    let kde = std::fs::read_to_string(home.join(".config/kdeglobals")).unwrap_or_default();
    if let Some(name) = value_in_section(&kde, "Icons", "Theme") {
        return Some(name);
    }
    let gtk = std::fs::read_to_string(home.join(".config/gtk-3.0/settings.ini")).unwrap_or_default();
    value_in_section(&gtk, "Settings", "gtk-icon-theme-name")
}

pub fn value_in_section(text: &str, section: &str, key: &str) -> Option<String> {
    let header = format!("[{section}]");
    let mut inside = false;
    for line in text.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            inside = line == header;
            continue;
        }
        if !inside {
            continue;
        }
        let Some((name, value)) = line.split_once('=') else {
            continue;
        };
        if name.trim() == key {
            let value = value.trim().trim_matches('"');
            if !value.is_empty() {
                return Some(value.to_owned());
            }
        }
    }
    None
}

pub fn inherits(index_theme: &str) -> Vec<String> {
    let Some(list) = value_in_section(index_theme, "Icon Theme", "Inherits") else {
        return Vec::new();
    };
    list.split(',').map(str::trim).filter(|name| !name.is_empty()).map(str::to_owned).collect()
}

fn search(directory: &Path, name: &str, depth: u32) -> Vec<PathBuf> {
    let mut found = Vec::new();
    for extension in ["svg", "svgz", "png"] {
        let here = directory.join(format!("{name}.{extension}"));
        if here.is_file() {
            found.push(here);
        }
    }
    if depth == 0 {
        return found;
    }
    let Ok(entries) = std::fs::read_dir(directory) else {
        return found;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            found.extend(search(&path, name, depth - 1));
        }
    }
    found
}

fn is_drawing(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "svg" || extension == "svgz")
}

pub fn pick(candidates: &[PathBuf], wanted: u32) -> Option<PathBuf> {
    let vector = candidates.iter().find(|path| is_drawing(path));
    if let Some(path) = vector {
        return Some(path.clone());
    }
    let mut best: Option<&PathBuf> = None;
    let mut best_distance = u32::MAX;
    for path in candidates {
        let size = size_in_path(path).unwrap_or(48);
        let distance = size.abs_diff(wanted);
        if distance < best_distance {
            best_distance = distance;
            best = Some(path);
        }
    }
    best.cloned()
}

pub fn size_in_path(path: &Path) -> Option<u32> {
    for part in path.components().rev() {
        let text = part.as_os_str().to_string_lossy();
        let first = text.split('x').next().unwrap_or("");
        if let Ok(size) = first.parse::<u32>() {
            return Some(size);
        }
    }
    None
}

fn load(path: &Path, size: u32) -> Option<Image> {
    match is_drawing(path) {
        true => load_svg(path, size),
        false => load_png(path).map(|image| crate::tray::scaled(&image, size)),
    }
}

fn load_svg(path: &Path, size: u32) -> Option<Image> {
    let data = std::fs::read(path).ok()?;
    let tree = resvg::usvg::Tree::from_data(&data, &resvg::usvg::Options::default()).ok()?;
    let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)?;
    let drawn = tree.size();
    let longest = drawn.width().max(drawn.height()).max(1.0);
    let scale = size as f32 / longest;
    let shift_x = (size as f32 - drawn.width() * scale) / 2.0;
    let shift_y = (size as f32 - drawn.height() * scale) / 2.0;
    let transform =
        resvg::tiny_skia::Transform::from_scale(scale, scale).post_translate(shift_x, shift_y);
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Some(Image { width: size, height: size, data: pixmap.data().to_vec() })
}

fn load_png(path: &Path) -> Option<Image> {
    let bytes = std::fs::read(path).ok()?;
    png_from_bytes(&bytes)
}

pub fn png_from_bytes(bytes: &[u8]) -> Option<Image> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().ok()?;
    let mut buffer = vec![0u8; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buffer).ok()?;
    let pixels = &buffer[..info.buffer_size()];
    let rgba = to_rgba(pixels, info.color_type)?;
    Some(Image { width: info.width, height: info.height, data: premultiplied(rgba) })
}

pub fn to_rgba(pixels: &[u8], colour: png::ColorType) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    match colour {
        png::ColorType::Rgba => out.extend_from_slice(pixels),
        png::ColorType::Rgb => {
            for chunk in pixels.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
        }
        png::ColorType::GrayscaleAlpha => {
            for chunk in pixels.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
        }
        png::ColorType::Grayscale => {
            for grey in pixels {
                out.extend_from_slice(&[*grey, *grey, *grey, 255]);
            }
        }
        png::ColorType::Indexed => return None,
    }
    Some(out)
}

pub fn premultiplied(mut rgba: Vec<u8>) -> Vec<u8> {
    for pixel in rgba.chunks_exact_mut(4) {
        let alpha = pixel[3] as u32;
        for channel in pixel.iter_mut().take(3) {
            *channel = ((*channel as u32 * alpha) / 255) as u8;
        }
    }
    rgba
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "looks at the icon themes on this machine"]
    fn what_this_machine_finds() {
        let started = std::time::Instant::now();
        let mut icons = Icons::new();
        for name in ["ark", "konsole", "nm-applet", "does-not-exist"] {
            let path = icons.path(name, None);
            let image = icons.image(name, None, 18).map(|image| (image.width, image.height));
            println!("{name}: {path:?} {image:?}");
        }
        println!("took {:?}", started.elapsed());
    }

    #[test]
    fn a_key_is_found_only_in_its_own_section() {
        let text = "[General]\nTheme=wrong\n[Icons]\nTheme=BeautyLine\n";
        assert_eq!(value_in_section(text, "Icons", "Theme").as_deref(), Some("BeautyLine"));
        assert_eq!(value_in_section(text, "Colors", "Theme"), None);
    }

    #[test]
    fn a_theme_can_lean_on_several_others() {
        let index = "[Icon Theme]\nName=BeautyLine\nInherits=breeze, hicolor\n";
        assert_eq!(inherits(index), vec!["breeze", "hicolor"]);
        assert!(inherits("[Icon Theme]\nName=Plain\n").is_empty());
    }

    #[test]
    fn the_size_is_read_from_the_folder_name() {
        assert_eq!(size_in_path(Path::new("/usr/share/icons/hicolor/22x22/apps/x.png")), Some(22));
        assert_eq!(size_in_path(Path::new("/usr/share/icons/breeze/apps/48/x.png")), Some(48));
        assert_eq!(size_in_path(Path::new("/usr/share/pixmaps/x.png")), None);
    }

    #[test]
    fn a_drawing_beats_any_picture_and_the_nearest_size_wins_otherwise() {
        let pictures = vec![
            PathBuf::from("/t/16x16/apps/a.png"),
            PathBuf::from("/t/24x24/apps/a.png"),
            PathBuf::from("/t/256x256/apps/a.png"),
        ];
        assert_eq!(pick(&pictures, 22), Some(PathBuf::from("/t/24x24/apps/a.png")));

        let mut with_drawing = pictures.clone();
        with_drawing.push(PathBuf::from("/t/scalable/apps/a.svg"));
        assert_eq!(pick(&with_drawing, 22), Some(PathBuf::from("/t/scalable/apps/a.svg")));

        let mut packed = pictures.clone();
        packed.push(PathBuf::from("/t/scalable/apps/a.svgz"));
        assert_eq!(pick(&packed, 22), Some(PathBuf::from("/t/scalable/apps/a.svgz")));
        assert_eq!(pick(&[], 22), None);
    }

    #[test]
    fn grey_pictures_turn_into_colour_ones() {
        let grey = to_rgba(&[10, 200], png::ColorType::GrayscaleAlpha).expect("pixels");
        assert_eq!(grey, vec![10, 10, 10, 200]);
        let plain = to_rgba(&[1, 2, 3], png::ColorType::Rgb).expect("pixels");
        assert_eq!(plain, vec![1, 2, 3, 255]);
    }

    #[test]
    fn colours_are_premultiplied_for_drawing() {
        assert_eq!(premultiplied(vec![255, 128, 0, 128]), vec![128, 64, 0, 128]);
    }

    #[test]
    fn a_drawing_on_disk_becomes_a_square_picture() {
        let folder = std::env::temp_dir().join("spectre-icon-test");
        std::fs::create_dir_all(folder.join("scalable/apps")).unwrap();
        let svg = r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="red"/></svg>"#;
        std::fs::write(folder.join("scalable/apps/spectre-test.svg"), svg).unwrap();

        let found = search(&folder, "spectre-test", SEARCH_DEPTH);
        let path = pick(&found, 22).expect("the drawing is found");
        let image = load(&path, 18).expect("it can be drawn");
        assert_eq!((image.width, image.height), (18, 18));
        assert_eq!(&image.data[0..4], &[255, 0, 0, 255], "the middle is red and solid");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}
