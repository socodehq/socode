//! A page's icon for its tab in Browser mode's sidebar (docs/native/modes.md).
//! Of the addresses Chromium reports (and the site's `/apple-touch-icon.png`),
//! the first that is at least as big as the sidebar draws it wins, else the
//! biggest; each is fetched once, or read from a `data:` URL, told apart by
//! its first bytes, and drawn ahead at the exact pixel sizes the sidebar
//! uses: an ICO's biggest frame, an SVG at each size, and other images
//! resampled with Lanczos (or doubled pixel for pixel when they are small).
//! Nothing here touches a browser profile: the request carries no cookies, as
//! Chrome's own favicon fetches do not.

use std::io::Read;
use std::time::Duration;

use image::{imageops, ImageEncoder as _, Rgba, RgbaImage};

/// Icons bigger than this are not icons.
const MAX_BYTES: u64 = 512 * 1024;
const TIMEOUT: Duration = Duration::from_secs(6);

/// What an icon's bytes are.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IconFormat {
    Png,
    Jpeg,
    Gif,
    Webp,
    Ico,
    Bmp,
    Svg,
}

/// The format of `bytes`, by their signature; `None` for anything else.
pub fn sniff(bytes: &[u8]) -> Option<IconFormat> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some(IconFormat::Png);
    }
    if bytes.starts_with(&[0xFF, 0xD8, 0xFF]) {
        return Some(IconFormat::Jpeg);
    }
    if bytes.starts_with(b"GIF87a") || bytes.starts_with(b"GIF89a") {
        return Some(IconFormat::Gif);
    }
    if bytes.len() >= 12 && &bytes[..4] == b"RIFF" && &bytes[8..12] == b"WEBP" {
        return Some(IconFormat::Webp);
    }
    if bytes.starts_with(&[0, 0, 1, 0]) {
        return Some(IconFormat::Ico);
    }
    if bytes.starts_with(b"BM") {
        return Some(IconFormat::Bmp);
    }
    let head = String::from_utf8_lossy(&bytes[..bytes.len().min(512)]).to_lowercase();
    if head.trim_start().starts_with('<') && head.contains("<svg") {
        return Some(IconFormat::Svg);
    }
    None
}

/// The icon at `url` (`http`, `https` or a base64 `data:` URL) and its
/// format. Blocks: call it off the main thread.
pub fn fetch(url: &str) -> Result<(Vec<u8>, IconFormat), String> {
    let bytes = if let Some(data) = url.strip_prefix("data:") {
        decode_data_url(data)?
    } else if url.starts_with("https://") || url.starts_with("http://") {
        download(url)?
    } else {
        return Err(format!("not an icon address: {url}"));
    };
    let format = sniff(&bytes).ok_or_else(|| "not an image".to_string())?;
    Ok((bytes, format))
}

/// A candidate's side for [`choose`] when it is a drawing, sharp at any size.
pub const SCALABLE: u32 = u32::MAX;
/// At most this many candidates are fetched for one page.
const MAX_CANDIDATES: usize = 6;
/// Raster icons bigger than this are shrunk once on arrival.
const MAX_SIDE: u32 = 512;

/// The addresses worth trying for a page's icon, best first: what the page
/// names (`icons`, as Chromium reports them) ranked by [`rank`], then the
/// site's `/apple-touch-icon.png`, which most sites keep at 180 pixels.
pub fn candidates(icons: &[String], page: &str) -> Vec<String> {
    let mut out = rank(icons);
    if let Some(touch) = touch_icon(page).filter(|touch| !out.contains(touch)) {
        out.push(touch);
    }
    out.truncate(MAX_CANDIDATES);
    out
}

/// `urls` best first, by what their names say of their size: those of 32
/// pixels or more (the smallest such first), then SVGs, then those that
/// say nothing, then the smaller ones (the biggest first). Addresses that
/// cannot be fetched and repeats are dropped.
pub fn rank(urls: &[String]) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for url in urls {
        let fetchable = ["https://", "http://", "data:"]
            .iter()
            .any(|scheme| url.starts_with(scheme));
        if fetchable && !out.contains(url) {
            out.push(url.clone());
        }
    }
    out.sort_by_key(|url| match (size_hint(url), is_svg(url)) {
        (Some(side), _) if side >= 32 => (0, side),
        (_, true) => (1, 0),
        (None, false) => (2, 0),
        (Some(side), false) => (3, u32::MAX - side),
    });
    out
}

/// The side an icon's address names: `192x192` anywhere in its file name,
/// or an Apple touch icon's number (180 when it gives none).
pub fn size_hint(url: &str) -> Option<u32> {
    if url.starts_with("data:") {
        return None;
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    let name = path.rsplit('/').next().unwrap_or(path).to_ascii_lowercase();
    let numbers: Vec<(usize, &str)> = number_runs(&name);
    for pair in numbers.windows(2) {
        let [(at, width), (next, height)] = pair else {
            continue;
        };
        let joined = *next == at + width.len() + 1 && name.as_bytes()[at + width.len()] == b'x';
        let side = |digits: &str| {
            digits
                .parse::<u32>()
                .ok()
                .filter(|n| (8..=2048).contains(n))
        };
        if let (true, Some(width), Some(height)) = (joined, side(width), side(height)) {
            return Some(width.max(height));
        }
    }
    if name.contains("apple-touch-icon") || name.contains("apple-icon") {
        let given = numbers
            .iter()
            .filter_map(|(_, digits)| digits.parse::<u32>().ok())
            .find(|side| (16..=1024).contains(side));
        return Some(given.unwrap_or(180));
    }
    None
}

/// The runs of ASCII digits in `text`, with where each starts.
fn number_runs(text: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = None;
    for (ix, byte) in text.bytes().chain(*b" ").enumerate() {
        match (byte.is_ascii_digit(), start) {
            (true, None) => start = Some(ix),
            (false, Some(from)) => {
                out.push((from, &text[from..ix]));
                start = None;
            }
            _ => {}
        }
    }
    out
}

fn is_svg(url: &str) -> bool {
    if let Some(data) = url.strip_prefix("data:") {
        return data.to_ascii_lowercase().starts_with("image/svg+xml");
    }
    let path = url.split(['?', '#']).next().unwrap_or(url);
    path.to_ascii_lowercase().ends_with(".svg")
}

/// `/apple-touch-icon.png` on `page`'s site, for http(s) pages.
pub fn touch_icon(page: &str) -> Option<String> {
    let url = url::Url::parse(page).ok()?;
    if !matches!(url.scheme(), "http" | "https") {
        return None;
    }
    Some(format!(
        "{}/apple-touch-icon.png",
        url.origin().ascii_serialization()
    ))
}

/// The first of `candidates` whose side reaches `pixels`, else the biggest
/// that loaded. `load` gives a candidate's side ([`SCALABLE`] for a drawing)
/// and what it made of it, or `None` when it failed; candidates after the
/// first good one are not loaded.
pub fn choose<T>(
    candidates: &[String],
    pixels: u32,
    mut load: impl FnMut(&str) -> Option<(u32, T)>,
) -> Option<T> {
    let mut best: Option<(u32, T)> = None;
    for url in candidates {
        let Some((side, icon)) = load(url) else {
            continue;
        };
        if side >= pixels {
            return Some(icon);
        }
        if best.as_ref().is_none_or(|(best, _)| side > *best) {
            best = Some((side, icon));
        }
    }
    best.map(|(_, icon)| icon)
}

/// An icon ready to draw: its side as it came ([`SCALABLE`] for an SVG) and
/// a square PNG for each pixel size asked for, in their order.
#[derive(Debug)]
pub struct Prepared {
    pub side: u32,
    pub pngs: Vec<(u32, Vec<u8>)>,
}

/// The icon at `url` drawn at each of `sizes` (in pixels). Blocks: call it
/// off the main thread.
pub fn load(url: &str, sizes: &[u32]) -> Result<Prepared, String> {
    let (bytes, format) = fetch(url)?;
    prepare(&bytes, format, sizes)
}

/// `bytes` drawn at each of `sizes`: an SVG rendered at each, an ICO's
/// biggest frame or any other image resampled ([`scale`]).
pub fn prepare(bytes: &[u8], format: IconFormat, sizes: &[u32]) -> Result<Prepared, String> {
    let draw = |side: u32, draw: &dyn Fn(u32) -> Result<RgbaImage, String>| {
        let pngs = sizes
            .iter()
            .map(|&size| Ok((size, png(&draw(size)?)?)))
            .collect::<Result<Vec<_>, String>>()?;
        Ok(Prepared { side, pngs })
    };
    if format == IconFormat::Svg {
        let tree = resvg::usvg::Tree::from_data(bytes, &resvg::usvg::Options::default())
            .map_err(|e| e.to_string())?;
        return draw(SCALABLE, &|size| render_svg(&tree, size));
    }
    let image = decode(bytes, format)?;
    let side = image.width().max(image.height());
    let image = if side > MAX_SIDE {
        scale(&image, MAX_SIDE)
    } else {
        image
    };
    draw(side, &|size| Ok(scale(&image, size)))
}

/// A raster icon's pixels; for an ICO, those of its biggest frame.
fn decode(bytes: &[u8], format: IconFormat) -> Result<RgbaImage, String> {
    let (bytes, format) = match format {
        IconFormat::Ico => largest_ico_frame(bytes).ok_or("no frame in the icon")?,
        _ => (bytes.to_vec(), format),
    };
    let format = match format {
        IconFormat::Png => image::ImageFormat::Png,
        IconFormat::Jpeg => image::ImageFormat::Jpeg,
        IconFormat::Gif => image::ImageFormat::Gif,
        IconFormat::Webp => image::ImageFormat::WebP,
        IconFormat::Ico => image::ImageFormat::Ico,
        IconFormat::Bmp => image::ImageFormat::Bmp,
        IconFormat::Svg => return Err("not a raster image".into()),
    };
    let image = image::load_from_memory_with_format(&bytes, format).map_err(|e| e.to_string())?;
    Ok(image.to_rgba8())
}

/// An ICO's biggest frame (by area, then colour depth), as a PNG when the
/// frame is one and as an ICO of that frame alone otherwise. The `image`
/// crate's own choice puts colour depth first and so can pick a 16-pixel
/// frame over a 48-pixel one.
pub fn largest_ico_frame(bytes: &[u8]) -> Option<(Vec<u8>, IconFormat)> {
    let u16_at = |at: usize| Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?));
    let u32_at = |at: usize| Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?));
    if u16_at(0)? != 0 || u16_at(2)? != 1 {
        return None;
    }
    let count = usize::from(u16_at(4)?);
    let mut best: Option<((u32, u16), usize)> = None;
    for ix in 0..count {
        let entry = 6 + 16 * ix;
        let side = |byte: u8| if byte == 0 { 256 } else { u32::from(byte) };
        let width = side(*bytes.get(entry)?);
        let height = side(*bytes.get(entry + 1)?);
        let depth = u16_at(entry + 6)?;
        let (size, offset) = (u32_at(entry + 8)? as usize, u32_at(entry + 12)? as usize);
        if offset.checked_add(size).is_none_or(|end| end > bytes.len()) || size == 0 {
            continue;
        }
        let score = (width * height, depth);
        if best.is_none_or(|(best, _)| score > best) {
            best = Some((score, entry));
        }
    }
    let (_, entry) = best?;
    let size = u32_at(entry + 8)? as usize;
    let offset = u32_at(entry + 12)? as usize;
    let data = &bytes[offset..offset + size];
    if data.starts_with(b"\x89PNG\r\n\x1a\n") {
        return Some((data.to_vec(), IconFormat::Png));
    }
    let mut ico = vec![0, 0, 1, 0, 1, 0];
    ico.extend_from_slice(&bytes[entry..entry + 12]);
    ico.extend_from_slice(&22u32.to_le_bytes());
    ico.extend_from_slice(data);
    Some((ico, IconFormat::Ico))
}

/// `image` fitted into a transparent `side` by `side` square: shrunk with
/// Lanczos3, grown by a whole factor pixel for pixel (a 16-pixel icon at
/// 32 stays as crisp as it was drawn), else with Catmull-Rom. Resampled
/// with premultiplied alpha, so edges do not darken.
pub fn scale(image: &RgbaImage, side: u32) -> RgbaImage {
    let (width, height) = image.dimensions();
    if width == side && height == side {
        return image.clone();
    }
    let longest = width.max(height).max(1);
    let fit =
        |length: u32| ((u64::from(length) * u64::from(side) / u64::from(longest)) as u32).max(1);
    let (new_width, new_height) = (fit(width), fit(height));
    let filter = if longest > side {
        imageops::FilterType::Lanczos3
    } else if side.is_multiple_of(longest) {
        imageops::FilterType::Nearest
    } else {
        imageops::FilterType::CatmullRom
    };
    let mut premultiplied = image::Rgba32FImage::from_fn(width, height, |x, y| {
        let [r, g, b, a] = image.get_pixel(x, y).0.map(|c| f32::from(c) / 255.);
        Rgba([r * a, g * a, b * a, a])
    });
    if (new_width, new_height) != (width, height) {
        premultiplied = imageops::resize(&premultiplied, new_width, new_height, filter);
    }
    let mut out = RgbaImage::new(side, side);
    let (left, top) = ((side - new_width) / 2, (side - new_height) / 2);
    for (x, y, pixel) in premultiplied.enumerate_pixels() {
        let [r, g, b, a] = pixel.0;
        let a = a.clamp(0., 1.);
        let channel = |c: f32| {
            let c = if a > 0. { c / a } else { 0. };
            (c.clamp(0., 1.) * 255.).round() as u8
        };
        let pixel = Rgba([channel(r), channel(g), channel(b), (a * 255.).round() as u8]);
        out.put_pixel(left + x, top + y, pixel);
    }
    out
}

/// An SVG fitted into a transparent `side` by `side` square.
fn render_svg(tree: &resvg::usvg::Tree, side: u32) -> Result<RgbaImage, String> {
    use resvg::tiny_skia::{Pixmap, Transform};
    let size = tree.size();
    let longest = size.width().max(size.height());
    if !longest.is_finite() || longest <= 0. {
        return Err("an empty drawing".into());
    }
    let scale = side as f32 / longest;
    let (left, top) = (
        (side as f32 - size.width() * scale) / 2.,
        (side as f32 - size.height() * scale) / 2.,
    );
    let mut pixmap = Pixmap::new(side, side).ok_or("an empty drawing")?;
    let transform = Transform::from_scale(scale, scale).post_translate(left, top);
    resvg::render(tree, transform, &mut pixmap.as_mut());
    let pixels = pixmap
        .pixels()
        .iter()
        .flat_map(|pixel| {
            let color = pixel.demultiply();
            [color.red(), color.green(), color.blue(), color.alpha()]
        })
        .collect();
    RgbaImage::from_raw(side, side, pixels).ok_or_else(|| "a short drawing".into())
}

fn png(image: &RgbaImage) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    image::codecs::png::PngEncoder::new(&mut out)
        .write_image(
            image.as_raw(),
            image.width(),
            image.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(out)
}

fn download(url: &str) -> Result<Vec<u8>, String> {
    let agent = ureq::AgentBuilder::new()
        .timeout(TIMEOUT)
        .redirects(4)
        .user_agent("Mozilla/5.0 (Macintosh) SOCode")
        .build();
    let response = agent.get(url).call().map_err(|e| e.to_string())?;
    let mut bytes = Vec::new();
    response
        .into_reader()
        .take(MAX_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err("icon too large".into());
    }
    Ok(bytes)
}

/// The bytes of a `data:` URL's body (after `data:`), base64 only.
fn decode_data_url(data: &str) -> Result<Vec<u8>, String> {
    use base64::Engine as _;
    let (meta, body) = data.split_once(',').ok_or("malformed data URL")?;
    if !meta.ends_with(";base64") {
        // Inline SVG is the only plain-text icon worth keeping.
        let text = percent_decode(body);
        return Ok(text.into_bytes());
    }
    base64::engine::general_purpose::STANDARD
        .decode(body.trim())
        .map_err(|e| e.to_string())
}

fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut ix = 0;
    while ix < bytes.len() {
        let hex = (bytes[ix] == b'%' && ix + 2 < bytes.len())
            .then(|| text.get(ix + 1..ix + 3))
            .flatten()
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        if let Some(byte) = hex {
            out.push(byte);
            ix += 3;
            continue;
        }
        out.push(bytes[ix]);
        ix += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icons_are_told_apart_by_their_first_bytes() {
        assert_eq!(sniff(b"\x89PNG\r\n\x1a\n...."), Some(IconFormat::Png));
        assert_eq!(sniff(&[0, 0, 1, 0, 1, 0]), Some(IconFormat::Ico));
        assert_eq!(sniff(b"GIF89a..."), Some(IconFormat::Gif));
        assert_eq!(sniff(b"RIFF\0\0\0\0WEBPVP8 "), Some(IconFormat::Webp));
        assert_eq!(
            sniff(b"  <?xml version='1.0'?><svg xmlns='x'/>"),
            Some(IconFormat::Svg)
        );
        assert_eq!(sniff(b"<!doctype html><html>"), None);
        assert_eq!(sniff(b""), None);
    }

    fn urls(list: &[&str]) -> Vec<String> {
        list.iter().map(|url| url.to_string()).collect()
    }

    #[test]
    fn icon_addresses_say_their_size() {
        assert_eq!(size_hint("https://a.test/favicon-32x32.png"), Some(32));
        assert_eq!(
            size_hint("https://a.test/icons/android-chrome-192x192.png?v=2"),
            Some(192)
        );
        assert_eq!(size_hint("https://a.test/apple-touch-icon.png"), Some(180));
        assert_eq!(
            size_hint("https://a.test/apple-touch-icon-152.png"),
            Some(152)
        );
        assert_eq!(size_hint("https://a.test/favicon.ico"), None);
        // Only the file name counts, and only sides that look like one.
        assert_eq!(size_hint("https://a.test/64x64/favicon.ico"), None);
        assert_eq!(size_hint("https://a.test/f.1x2.png"), None);
        assert_eq!(size_hint("data:image/png;base64,32x32"), None);
    }

    #[test]
    fn candidates_put_big_icons_first_and_the_touch_icon_last() {
        let reported = urls(&[
            "https://a.test/favicon.ico",
            "https://a.test/favicon-16x16.png",
            "https://cdn.a.test/icon.svg",
            "https://a.test/favicon-192x192.png",
            "https://a.test/favicon-32x32.png",
            "chrome://favicon/x",
            "https://a.test/favicon.ico",
        ]);
        assert_eq!(
            candidates(&reported, "https://www.a.test/page?q=1"),
            urls(&[
                "https://a.test/favicon-32x32.png",
                "https://a.test/favicon-192x192.png",
                "https://cdn.a.test/icon.svg",
                "https://a.test/favicon.ico",
                "https://a.test/favicon-16x16.png",
                "https://www.a.test/apple-touch-icon.png",
            ])
        );
        // A page that names the touch icon itself does not get it twice,
        // and pages off the web get none.
        let named = urls(&["http://a.test:8080/apple-touch-icon.png"]);
        assert_eq!(candidates(&named, "http://a.test:8080/"), named);
        assert!(candidates(&[], "file:///tmp/a.html").is_empty());
        assert_eq!(
            candidates(&urls(&["data:image/svg+xml,%3Csvg/%3E"]), "about:blank"),
            urls(&["data:image/svg+xml,%3Csvg/%3E"])
        );
    }

    #[test]
    fn the_first_big_enough_icon_wins_else_the_biggest() {
        let sides = |url: &str| match url {
            "small" => Some((16, url.to_string())),
            "failed" => None,
            "medium" => Some((24, url.to_string())),
            "big" => Some((180, url.to_string())),
            "drawing" => Some((SCALABLE, url.to_string())),
            _ => unreachable!(),
        };
        let mut loaded = Vec::new();
        let chosen = choose(&urls(&["small", "failed", "big", "drawing"]), 32, |url| {
            loaded.push(url.to_string());
            sides(url)
        });
        assert_eq!(chosen.as_deref(), Some("big"));
        // Nothing after the winner is fetched.
        assert_eq!(loaded, urls(&["small", "failed", "big"]));
        let chosen = choose(&urls(&["small", "medium", "failed"]), 32, sides);
        assert_eq!(chosen.as_deref(), Some("medium"));
        assert_eq!(
            choose(&urls(&["drawing"]), 32, sides).as_deref(),
            Some("drawing")
        );
        assert_eq!(choose(&urls(&["failed"]), 32, sides), None);
    }

    fn solid(side: u32, color: [u8; 4]) -> RgbaImage {
        RgbaImage::from_pixel(side, side, Rgba(color))
    }

    fn png_of(image: &RgbaImage) -> Vec<u8> {
        png(image).unwrap()
    }

    /// An ICO holding `frames` (width, height, colour depth, data).
    fn ico(frames: &[(u8, u8, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = vec![0, 0, 1, 0, frames.len() as u8, 0];
        let mut offset = 6 + 16 * frames.len() as u32;
        for (width, height, depth, data) in frames {
            out.extend_from_slice(&[*width, *height, 0, 0, 1, 0]);
            out.extend_from_slice(&depth.to_le_bytes());
            out.extend_from_slice(&(data.len() as u32).to_le_bytes());
            out.extend_from_slice(&offset.to_le_bytes());
            offset += data.len() as u32;
        }
        for (.., data) in frames {
            out.extend_from_slice(data);
        }
        out
    }

    #[test]
    fn icos_give_their_biggest_frame() {
        let small = png_of(&solid(16, [255, 0, 0, 255]));
        let big = png_of(&solid(48, [0, 0, 255, 255]));
        // The deeper 16-pixel frame first: the `image` crate would take it.
        let bytes = ico(&[(16, 16, 32, small), (48, 48, 8, big.clone())]);
        let (frame, format) = largest_ico_frame(&bytes).unwrap();
        assert_eq!((frame, format), (big, IconFormat::Png));
        let prepared = prepare(&bytes, IconFormat::Ico, &[32]).unwrap();
        assert_eq!(prepared.side, 48);
        let drawn = image::load_from_memory(&prepared.pngs[0].1)
            .unwrap()
            .to_rgba8();
        assert_eq!(drawn.dimensions(), (32, 32));
        assert_eq!(drawn.get_pixel(16, 16).0, [0, 0, 255, 255]);
        // A frame that runs past the file is skipped; none at all is none.
        let mut broken = ico(&[(64, 64, 32, vec![1, 2, 3])]);
        broken.truncate(broken.len() - 1);
        assert!(largest_ico_frame(&broken).is_none());
        assert!(largest_ico_frame(b"\x89PNG").is_none());
    }

    #[test]
    fn bitmap_frames_come_back_as_an_ico_of_their_own() {
        // A 1x1 32-bit DIB: header, one BGRA pixel, the AND mask's row.
        let mut dib = Vec::new();
        for value in [40u32, 1, 2] {
            dib.extend_from_slice(&value.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes());
        dib.extend_from_slice(&32u16.to_le_bytes());
        dib.extend_from_slice(&[0; 24]);
        dib.extend_from_slice(&[0, 255, 0, 255]);
        dib.extend_from_slice(&[0; 4]);
        let bytes = ico(&[(1, 1, 32, dib.clone()), (0, 0, 32, Vec::new())]);
        let (frame, format) = largest_ico_frame(&bytes).unwrap();
        assert_eq!(format, IconFormat::Ico);
        assert_eq!(&frame[22..], dib.as_slice());
        let pixels = decode(&frame, IconFormat::Ico).unwrap();
        assert_eq!(pixels.get_pixel(0, 0).0, [0, 255, 0, 255]);
    }

    #[test]
    fn icons_are_scaled_to_the_exact_size() {
        // Shrunk smoothly: a 256-pixel checkerboard averages out.
        let board = RgbaImage::from_fn(256, 256, |x, y| {
            Rgba(if (x + y) % 2 == 0 {
                [0, 0, 0, 255]
            } else {
                [255, 255, 255, 255]
            })
        });
        let small = scale(&board, 32);
        assert_eq!(small.dimensions(), (32, 32));
        let [r, ..] = small.get_pixel(16, 16).0;
        assert!((100..=155).contains(&r), "{r}");
        // Doubled pixel for pixel: no blur between a 16-pixel icon's halves.
        let halves = RgbaImage::from_fn(16, 16, |x, _| {
            Rgba(if x < 8 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            })
        });
        let doubled = scale(&halves, 32);
        assert_eq!(doubled.get_pixel(15, 0).0, [255, 0, 0, 255]);
        assert_eq!(doubled.get_pixel(16, 0).0, [0, 0, 255, 255]);
        // A wide image sits in the middle of a transparent square.
        let wide = RgbaImage::from_pixel(64, 32, Rgba([10, 20, 30, 255]));
        let fitted = scale(&wide, 32);
        assert_eq!(fitted.dimensions(), (32, 32));
        assert_eq!(fitted.get_pixel(0, 0).0[3], 0);
        assert_eq!(fitted.get_pixel(16, 16).0, [10, 20, 30, 255]);
        // Transparent edges keep their colour rather than going dark.
        let edge = RgbaImage::from_fn(64, 64, |x, _| {
            Rgba(if x < 32 {
                [255, 255, 255, 0]
            } else {
                [200, 0, 0, 255]
            })
        });
        let [r, g, _, a] = scale(&edge, 32).get_pixel(16, 16).0;
        assert!(a > 0 && r >= 190 && g == 0, "{r} {g} {a}");
    }

    #[test]
    fn svgs_are_drawn_at_each_size() {
        let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><rect width="16" height="16" fill="lime"/></svg>"#;
        let prepared = prepare(svg, IconFormat::Svg, &[32, 48]).unwrap();
        assert_eq!(prepared.side, SCALABLE);
        let sizes: Vec<u32> = prepared.pngs.iter().map(|(size, _)| *size).collect();
        assert_eq!(sizes, [32, 48]);
        let drawn = image::load_from_memory(&prepared.pngs[1].1)
            .unwrap()
            .to_rgba8();
        assert_eq!(drawn.dimensions(), (48, 48));
        assert_eq!(drawn.get_pixel(0, 0).0, [0, 255, 0, 255]);
        assert!(prepare(b"<svg", IconFormat::Svg, &[32]).is_err());
    }

    #[test]
    fn raster_icons_keep_their_own_side() {
        let bytes = png_of(&solid(16, [1, 2, 3, 255]));
        let prepared = prepare(&bytes, IconFormat::Png, &[32, 40]).unwrap();
        assert_eq!(prepared.side, 16);
        let drawn = image::load_from_memory(&prepared.pngs[1].1)
            .unwrap()
            .to_rgba8();
        assert_eq!(drawn.dimensions(), (40, 40));
    }

    #[test]
    fn data_urls_decode_without_a_request() {
        let (bytes, format) = fetch("data:image/png;base64,iVBORw0KGgo=").unwrap();
        assert_eq!(format, IconFormat::Png);
        assert_eq!(bytes.len(), 8);
        let (svg, format) =
            fetch("data:image/svg+xml,%3Csvg%20xmlns='http://www.w3.org/2000/svg'/%3E").unwrap();
        assert_eq!(format, IconFormat::Svg);
        assert!(String::from_utf8(svg).unwrap().starts_with("<svg"));
        assert!(fetch("chrome://favicon").is_err());
    }
}
