//! SVG pictures, drawn by resvg: the same in every package, whatever the computer has, and from
//! what is in the file alone. Nothing outside it is read: no other files, nothing from the web.

use std::sync::{Arc, LazyLock};

use resvg::{tiny_skia, usvg};

/// A file larger than this is not read.
pub const MAX_BYTES: u64 = 16 << 20;
/// Neither side is drawn longer than this.
const MAX_SIDE: u32 = 4096;
/// Shown at most this much larger than it says it is.
const MAX_GROWTH: f32 = 4.0;

/// Whether these first bytes of a file are of an SVG picture.
pub fn is_svg(head: &[u8]) -> bool {
    let text = String::from_utf8_lossy(&head[..head.len().min(4096)]);
    let mut rest = text.trim_start_matches('\u{feff}').trim_start();
    // What may come before the picture: the XML declaration, comments, the document type.
    loop {
        if rest.starts_with("<svg") {
            return true;
        }
        let end = if rest.starts_with("<?") {
            rest.find("?>").map(|at| at + 2)
        } else if rest.starts_with("<!--") {
            rest.find("-->").map(|at| at + 3)
        } else if rest.starts_with("<!DOCTYPE") || rest.starts_with("<!doctype") {
            rest.find('>').map(|at| at + 1)
        } else {
            None
        };
        let Some(end) = end else {
            return false;
        };
        rest = rest[end..].trim_start();
    }
}

/// The computer's fonts, read once, for text in pictures.
static FONTS: LazyLock<Arc<usvg::fontdb::Database>> = LazyLock::new(|| {
    let mut fonts = usvg::fontdb::Database::new();
    fonts.load_system_fonts();
    Arc::new(fonts)
});

fn options() -> usvg::Options<'static> {
    let mut options = usvg::Options {
        // Relative paths in the picture lead nowhere.
        resources_dir: None,
        font_family: "sans-serif".into(),
        fontdb: FONTS.clone(),
        ..Default::default()
    };
    // Pictures inside the picture, as data, are drawn; any other address is not followed.
    options.image_href_resolver = usvg::ImageHrefResolver {
        resolve_data: usvg::ImageHrefResolver::default_data_resolver(),
        resolve_string: Box::new(|_, _| None),
    };
    options
}

/// A drawn picture: premultiplied RGBA rows.
pub struct Drawn {
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Draws the picture within `most_wide` × `most_high`, at no more than `growth` times the size
/// it says it is.
pub fn draw(data: &[u8], most_wide: u32, most_high: u32, growth: f32) -> Option<Drawn> {
    let tree = usvg::Tree::from_data(data, &options()).ok()?;
    let size = tree.size();
    let (width, height) = (size.width(), size.height());
    if !(width.is_finite() && height.is_finite() && width > 0.0 && height > 0.0) {
        return None;
    }
    let most_wide = most_wide.clamp(1, MAX_SIDE) as f32;
    let most_high = most_high.clamp(1, MAX_SIDE) as f32;
    let fit = (most_wide / width)
        .min(most_high / height)
        .min(growth.clamp(f32::MIN_POSITIVE, MAX_GROWTH));
    let side = |length: f32| ((length * fit).round() as u32).clamp(1, MAX_SIDE);
    let (shown_wide, shown_high) = (side(width), side(height));
    let mut pixels = tiny_skia::Pixmap::new(shown_wide, shown_high)?;
    let transform =
        tiny_skia::Transform::from_scale(shown_wide as f32 / width, shown_high as f32 / height);
    resvg::render(&tree, transform, &mut pixels.as_mut());
    Some(Drawn {
        bytes: pixels.take(),
        width: shown_wide,
        height: shown_high,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SQUARE: &str = r##"<svg xmlns="http://www.w3.org/2000/svg" width="20" height="10">
        <rect width="10" height="10" fill="#ff0000"/>
    </svg>"##;

    fn pixel(drawn: &Drawn, x: u32, y: u32) -> [u8; 4] {
        let at = ((y * drawn.width + x) * 4) as usize;
        drawn.bytes[at..at + 4].try_into().unwrap()
    }

    #[test]
    fn svg_is_told_from_other_files() {
        assert!(is_svg(SQUARE.as_bytes()));
        assert!(is_svg(
            b"\xef\xbb\xbf<?xml version=\"1.0\"?>\n<!-- drawn -->\n<!DOCTYPE svg>\n<svg/>"
        ));
        assert!(!is_svg(b"\x89PNG\r\n\x1a\n"));
        assert!(!is_svg(b"<html><svg/></html>"));
        assert!(!is_svg(b"<?xml version=\"1.0\"?><feed/>"));
        assert!(!is_svg(b"<!-- never ends"));
    }

    #[test]
    fn it_is_drawn_to_fit_and_sharp() {
        let drawn = draw(SQUARE.as_bytes(), 420, 320, 2.0).unwrap();
        // Twice as large: as large as it says it is, at a scale of two.
        assert_eq!((drawn.width, drawn.height), (40, 20));
        assert_eq!(pixel(&drawn, 5, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&drawn, 30, 5), [0, 0, 0, 0]);
        // Larger than the room: made smaller to fit, keeping its shape.
        let drawn = draw(SQUARE.as_bytes(), 10, 320, 2.0).unwrap();
        assert_eq!((drawn.width, drawn.height), (10, 5));
        // However large it says it is.
        let huge = r#"<svg xmlns="http://www.w3.org/2000/svg" width="900000" height="1"/>"#;
        let drawn = draw(huge.as_bytes(), u32::MAX, u32::MAX, 100.0).unwrap();
        assert_eq!((drawn.width, drawn.height), (MAX_SIDE, 1));
        assert!(draw(b"<svg", 10, 10, 1.0).is_none());
        assert!(draw(b"not a picture", 10, 10, 1.0).is_none());
    }

    /// Text in pictures is written with the fonts of the computer, or of the Flatpak's runtime.
    /// Run inside the Flatpak too: `-- --ignored --exact svg::tests::from_the_flatpak_...`.
    #[test]
    #[ignore = "needs the computer's fonts, or the Flatpak's"]
    fn from_the_flatpak_pictures_have_their_text() {
        assert!(!FONTS.is_empty(), "no fonts");
        let text = r##"<svg xmlns="http://www.w3.org/2000/svg" width="200" height="40">
            <text x="4" y="30" font-size="28" fill="#000">Tide 3.1 m</text></svg>"##;
        let drawn = draw(text.as_bytes(), 200, 40, 1.0).unwrap();
        let inked = drawn.bytes.chunks(4).filter(|pixel| pixel[3] > 0).count();
        assert!(inked > 200, "only {inked} pixels have ink");
    }

    #[test]
    fn nothing_outside_the_picture_is_read() {
        let folder = tempfile::tempdir().unwrap();
        let red = folder.path().join("red.svg");
        std::fs::write(&red, SQUARE).unwrap();
        let outside = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"
                width="10" height="10">
                <image width="10" height="10" xlink:href="{}"/>
                <image width="10" height="10" href="file://{}"/>
                <image width="10" height="10" href="https://example.com/a.png"/>
            </svg>"#,
            red.display(),
            red.display()
        );
        let drawn = draw(outside.as_bytes(), 10, 10, 1.0).unwrap();
        assert!(drawn.bytes.iter().all(|byte| *byte == 0));
        // What is inside it, as data, is drawn.
        let inside = format!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10">
                <image width="10" height="10" href="data:image/svg+xml;utf8,{}"/>
            </svg>"#,
            SQUARE
                .replace('#', "%23")
                .replace('"', "'")
                .replace('<', "%3C")
                .replace('>', "%3E")
        );
        let drawn = draw(inside.as_bytes(), 10, 10, 1.0).unwrap();
        // Twice as wide as high, it is in the middle.
        assert_eq!(pixel(&drawn, 2, 5), [255, 0, 0, 255]);
        assert_eq!(pixel(&drawn, 2, 1), [0, 0, 0, 0]);
    }
}
