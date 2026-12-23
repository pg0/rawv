//! SVG pictures, plain or gzipped (`.svgz`), rendered by `resvg`.
//!
//! The picture is drawn on white paper, as browsers show it, so the pixels are opaque.
//! Images an SVG refers to are read from data URLs only, never from files or the network.

use std::fs::File;
use std::io::Read;
use std::path::Path;
use std::sync::{Arc, LazyLock};

use parking_lot::Mutex;
use resvg::{tiny_skia, usvg};

use super::MediaError;
use super::pixels::{Channels, Pixels};
use super::svg_limits::{self, Budget};
use crate::theme;

/// The long edge of an SVG shown in the viewer, whatever size the file states.
pub const RENDER_LONG_EDGE: u32 = 4096;

/// Loads the system's fonts when the first text needs one, once per process.
static FONTS: LazyLock<usvg::FontdbResolver> = LazyLock::new(usvg::FontdbResolver::system);

/// The most SVGs inside each other through data URLs.
const MAX_NESTING: u32 = 3;

/// The bytes of the file at `path`, cut off just past the size [`decode`] refuses.
pub fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    let mut data = Vec::new();
    File::open(path)?
        .take(svg_limits::MAX_BYTES as u64 + 1)
        .read_to_end(&mut data)?;
    Ok(data)
}

/// The picture of an SVG file's bytes, rendered so that its long edge is `long_edge`.
pub fn decode(data: &[u8], long_edge: u32) -> Result<Pixels, MediaError> {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name("svg".to_owned())
            .stack_size(svg_limits::STACK_BYTES)
            .spawn_scoped(scope, || render(data, long_edge))?
            .join()
            .map_err(|_| MediaError::new("SVG: the renderer failed on this file"))?
    })
}

/// [`decode`], on a stack deep enough for the limits.
fn render(data: &[u8], long_edge: u32) -> Result<Pixels, MediaError> {
    let mut budget = Budget::default();
    let (text, _) = budget.admit(data)?;
    // What the SVGs in data URLs use up, how deep we are in them, and why one was refused.
    let nested = Mutex::new((budget, 0, None));
    let load_data = usvg::ImageHrefResolver::default_data_resolver();
    let resolvers = usvg::Resolvers {
        image_href: usvg::ImageHrefResolver {
            resolve_data: Box::new(|mime, data, options, resolvers| {
                if !is_svg(mime, &data) {
                    return load_data(mime, data, options, resolvers);
                }
                let (admitted, levels) = {
                    let (budget, depth, refused) = &mut *nested.lock();
                    if refused.is_some() {
                        return None;
                    }
                    let admitted = if *depth < MAX_NESTING {
                        budget.admit(&data)
                    } else {
                        Err(MediaError::new("SVG: too many SVGs inside each other"))
                    };
                    match admitted {
                        Ok((text, levels)) => {
                            *depth += 1;
                            (Arc::new(text.into_owned().into_bytes()), levels)
                        }
                        Err(error) => {
                            *refused = Some(error);
                            return None;
                        }
                    }
                };
                let image = load_data(mime, admitted, options, resolvers);
                let (budget, depth, _) = &mut *nested.lock();
                budget.release(levels);
                *depth -= 1;
                image
            }),
            // Any other reference is a path: a local file or a network share.
            resolve_string: Box::new(|_, _, _| None),
        },
        font: &*FONTS,
    };
    let tree = usvg::Tree::from_str(&text, &usvg::Options::default(), &resolvers)
        .map_err(|error| MediaError::new(format!("SVG: {error}")))?;
    if let Some(error) = nested.lock().2.take() {
        return Err(error);
    }
    let size = tree.size();
    let scale = long_edge as f32 / size.width().max(size.height());
    let width = ((size.width() * scale).round() as u32).max(1);
    let height = ((size.height() * scale).round() as u32).max(1);
    let mut pixmap = tiny_skia::Pixmap::new(width, height)
        .ok_or_else(|| MediaError::new("SVG: no memory for the picture"))?;
    let [red, green, blue, _] = theme::SVG_PAPER.to_array();
    pixmap.fill(tiny_skia::Color::from_rgba8(red, green, blue, 255));
    let transform = tiny_skia::Transform::from_scale(
        width as f32 / size.width(),
        height as f32 / size.height(),
    );
    svg_limits::check_rendering(&tree, transform, [width, height])?;
    resvg::render(&tree, transform, &mut pixmap.as_mut());
    Ok(Pixels {
        size: [width, height],
        channels: Channels::Rgba,
        data: pixmap.take(),
    })
}

/// Whether the data resolver parses this data URL as an SVG.
fn is_svg(mime: &str, data: &[u8]) -> bool {
    use image::ImageFormat::{Gif, Jpeg, Png, WebP};
    mime == "image/svg+xml"
        || (mime == "text/plain"
            && !matches!(image::guess_format(data), Ok(Png | Jpeg | Gif | WebP)))
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use super::*;

    const RED: [u8; 4] = [255, 0, 0, 255];
    const WHITE: [u8; 4] = [255, 255, 255, 255];

    /// A gzipped 8x4 SVG filled with red.
    const SVGZ: &[u8] = &[
        0x1F, 0x8B, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0xFF, 0x6D, 0xCC, 0x49, 0x0A, 0x80,
        0x30, 0x0C, 0x40, 0xD1, 0xAB, 0x94, 0xB8, 0x6F, 0x82, 0xBA, 0x10, 0x69, 0x7B, 0x19, 0xED,
        0x04, 0x75, 0xA0, 0x0D, 0xC6, 0xE3, 0xAB, 0x7B, 0xD7, 0xFF, 0xF1, 0x4D, 0xBB, 0xA2, 0xBA,
        0xB7, 0xB2, 0x37, 0x0B, 0x89, 0xF9, 0x9C, 0x11, 0x45, 0x44, 0xCB, 0xA0, 0x8F, 0x1A, 0xB1,
        0x27, 0x22, 0x7C, 0x05, 0x28, 0xC9, 0x2B, 0x27, 0x0B, 0x13, 0xA8, 0xE4, 0x73, 0x4C, 0x6C,
        0x61, 0x04, 0x67, 0xAA, 0x5F, 0xF8, 0x37, 0xA9, 0x90, 0x4B, 0xB1, 0xD0, 0x05, 0x22, 0x40,
        0x67, 0xBE, 0x87, 0x7B, 0x00, 0xD8, 0xED, 0x69, 0x5F, 0x6B, 0x00, 0x00, 0x00,
    ];

    fn svg(width: u32, height: u32, body: &str) -> Vec<u8> {
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{width}\" height=\"{height}\">{body}</svg>"
        )
        .into_bytes()
    }

    fn pixel(pixels: &Pixels, x: u32, y: u32) -> [u8; 4] {
        let index = (y * pixels.size[0] + x) as usize * 4;
        [0, 1, 2, 3].map(|channel| pixels.data[index + channel])
    }

    /// A data URL with every byte percent-encoded.
    fn data_url(mime: &str, bytes: &[u8]) -> String {
        let encoded: String = bytes.iter().map(|byte| format!("%{byte:02X}")).collect();
        format!("data:{mime},{encoded}")
    }

    fn image(href: &str) -> Vec<u8> {
        svg(
            8,
            8,
            &format!("<image href=\"{href}\" width=\"8\" height=\"8\"/>"),
        )
    }

    #[test]
    fn the_long_edge_is_the_asked_one_and_the_aspect_is_kept() {
        let wide = decode(&svg(200, 100, ""), 400).expect("wide");
        assert_eq!(wide.size, [400, 200]);
        let tall = decode(&svg(10, 40, ""), 400).expect("tall");
        assert_eq!(tall.size, [100, 400]);
        let thin = decode(&svg(100_000, 1, ""), 400).expect("thin");
        assert_eq!(thin.size, [400, 1]);
    }

    #[test]
    fn shapes_land_in_place_on_white_paper() {
        let data = svg(8, 4, "<rect width=\"4\" height=\"4\" fill=\"#f00\"/>");
        let pixels = decode(&data, 80).expect("decode");
        assert_eq!(pixel(&pixels, 20, 20), RED);
        assert_eq!(pixel(&pixels, 60, 20), WHITE);
    }

    #[test]
    fn referenced_files_are_not_read() {
        let name = format!("rawv-test-{}-href.png", std::process::id());
        let path = std::env::temp_dir().join(name);
        image::RgbaImage::from_pixel(8, 8, image::Rgba(RED))
            .save(&path)
            .expect("write png");
        let png = std::fs::read(&path).expect("read png");
        let file = path.to_string_lossy().replace('\\', "/");

        let external = decode(&image(&file), 8).expect("external");
        let nested_svg = data_url("image/svg+xml", &image(&file));
        let nested = decode(&image(&nested_svg), 8).expect("nested");
        let inline = decode(&image(&data_url("image/png", &png)), 8).expect("inline");
        std::fs::remove_file(&path).expect("remove png");

        assert_eq!(pixel(&external, 4, 4), WHITE);
        assert_eq!(pixel(&nested, 4, 4), WHITE);
        assert_eq!(pixel(&inline, 4, 4), RED);
    }

    #[test]
    fn gzipped_files_are_read() {
        let pixels = decode(SVGZ, 8).expect("svgz");
        assert_eq!(pixels.size, [8, 4]);
        assert_eq!(pixel(&pixels, 4, 2), RED);
    }

    /// `n` elements in `<defs>`, each referring to the next, and a shape using the first.
    fn chain(n: usize, link: impl Fn(usize, Option<usize>) -> String, first: &str) -> Vec<u8> {
        let links: String = (0..n)
            .map(|i| link(i, (i + 1 < n).then_some(i + 1)))
            .collect();
        svg(100, 100, &format!("<defs>{links}</defs>{first}"))
    }

    /// The attribute `name="url(#a<next>)"`, if there is a next link.
    fn url(name: &str, next: Option<usize>) -> String {
        next.map_or_else(String::new, |next| format!("{name}=\"url(#a{next})\""))
    }

    const SQUARE: &str = "<rect width=\"100\" height=\"100\"";

    fn patterns(n: usize) -> Vec<u8> {
        let link = |i, next: Option<usize>| {
            let fill = next.map_or_else(|| "red".to_owned(), |next| format!("url(#a{next})"));
            format!(
                "<pattern id=\"a{i}\" width=\"100\" height=\"100\" patternUnits=\"userSpaceOnUse\">\
                 {SQUARE} fill=\"{fill}\"/></pattern>"
            )
        };
        chain(n, link, &format!("{SQUARE} fill=\"url(#a0)\"/>"))
    }

    /// Patterns chained through classes of a style sheet.
    fn styled_patterns(n: usize) -> Vec<u8> {
        let rules: String = (1..n)
            .map(|i| format!(".c{i}{{fill:url(#a{i})}}"))
            .collect();
        let link = |i, next: Option<usize>| {
            let class = next.map_or_else(String::new, |next| format!("class=\"c{next}\""));
            format!(
                "<pattern id=\"a{i}\" width=\"100\" height=\"100\" patternUnits=\"userSpaceOnUse\">\
                 {SQUARE} {class}/></pattern>"
            )
        };
        let first = format!("<style>{rules}</style>{SQUARE} fill=\"url(#a0)\"/>");
        chain(n, link, &first)
    }

    /// A chain whose references are all in the second `<style>`, after a first one that ends
    /// inside a comment: joined, the two would hide every rule.
    fn split_style_chain(n: usize, property: &str) -> Vec<u8> {
        let rules: String = (1..n)
            .map(|i| format!(".c{i}{{{property}:url(#a{i})}}"))
            .collect();
        let link = |i, next: Option<usize>| {
            let class = next.map_or_else(String::new, |next| format!("class=\"c{next}\""));
            match property {
                "fill" => format!(
                    "<pattern id=\"a{i}\" width=\"100\" height=\"100\" \
                     patternUnits=\"userSpaceOnUse\">{SQUARE} {class}/></pattern>"
                ),
                "filter" => format!(
                    "<filter id=\"a{i}\"><feImage href=\"#e{i}\"/></filter>\
                     <rect id=\"e{i}\" width=\"100\" height=\"100\" {class}/>"
                ),
                _ => format!(
                    "<marker id=\"a{i}\"><path d=\"M0 0L9 9\" stroke=\"red\" {class}/></marker>"
                ),
            }
        };
        let first = match property {
            "marker-start" => "<path d=\"M0 0L9 9\" marker-start=\"url(#a0)\"/>".to_owned(),
            _ => format!("{SQUARE} {property}=\"url(#a0)\"/>"),
        };
        let styles = format!("<style>/*</style><style>{rules}</style>{first}");
        chain(n, link, &styles)
    }

    fn clip_paths(n: usize) -> Vec<u8> {
        let link = |i, next| {
            let next = url("clip-path", next);
            format!("<clipPath id=\"a{i}\" {next}>{SQUARE}/></clipPath>")
        };
        chain(n, link, &format!("{SQUARE} clip-path=\"url(#a0)\"/>"))
    }

    fn masks(n: usize) -> Vec<u8> {
        let link = |i, next| {
            let next = url("mask", next);
            format!("<mask id=\"a{i}\" {next}>{SQUARE} fill=\"white\"/></mask>")
        };
        chain(n, link, &format!("{SQUARE} mask=\"url(#a0)\"/>"))
    }

    fn filters(n: usize) -> Vec<u8> {
        let link = |i, next| {
            let next = url("filter", next);
            format!(
                "<filter id=\"a{i}\"><feImage href=\"#e{i}\"/></filter>\
                 <rect id=\"e{i}\" width=\"100\" height=\"100\" {next}/>"
            )
        };
        chain(n, link, &format!("{SQUARE} filter=\"url(#a0)\"/>"))
    }

    fn uses(n: usize) -> Vec<u8> {
        let link = |i, next: Option<usize>| {
            let inner = next.map_or_else(
                || format!("{SQUARE}/>"),
                |next| format!("<use href=\"#a{next}\"/>"),
            );
            format!("<g id=\"a{i}\">{inner}</g>")
        };
        chain(n, link, "<use href=\"#a0\"/>")
    }

    fn markers(n: usize) -> Vec<u8> {
        let link = |i, next| {
            let next = url("marker-start", next);
            format!(
                "<marker id=\"a{i}\" markerWidth=\"100\" markerHeight=\"100\">\
                 <path d=\"M0 0L9 9\" stroke=\"red\" {next}/></marker>"
            )
        };
        let first = "<path d=\"M0 0L9 9\" stroke=\"red\" marker-start=\"url(#a0)\"/>";
        chain(n, link, first)
    }

    fn nested(n: usize, open: &str, inner: &str, close: &str) -> Vec<u8> {
        let body = format!("{}{inner}{}", open.repeat(n), close.repeat(n));
        svg(100, 100, &body)
    }

    fn groups(n: usize) -> Vec<u8> {
        nested(n, "<g>", &format!("{SQUARE}/>"), "</g>")
    }

    fn inner_svgs(n: usize) -> Vec<u8> {
        nested(n, "<svg>", &format!("{SQUARE}/>"), "</svg>")
    }

    fn spans(n: usize) -> Vec<u8> {
        let body = format!(
            "<text y=\"50\">{}x{}</text>",
            "<tspan>".repeat(n),
            "</tspan>".repeat(n)
        );
        svg(100, 100, &body)
    }

    fn refused(data: &[u8], long_edge: u32) -> String {
        match decode(data, long_edge) {
            Ok(_) => panic!("not refused"),
            Err(error) => error.to_string(),
        }
    }

    #[test]
    fn deep_nesting_and_long_chains_are_refused_and_shorter_ones_render() {
        type Make = fn(usize) -> Vec<u8>;
        let cases: [(&str, Make, usize); 10] = [
            ("pattern", patterns, 500),
            ("style sheet", styled_patterns, 500),
            ("clipPath", clip_paths, 500),
            ("mask", masks, 500),
            ("filter", filters, 300),
            // `usvg` itself stops `<use>` chains at 1024 levels.
            ("use", uses, 300),
            ("marker", markers, 500),
            ("g", groups, 1000),
            ("svg", inner_svgs, 1000),
            ("tspan", spans, 1000),
        ];
        for (name, make, under) in cases {
            let shorter = decode(&make(under), 64).map(|_| ());
            assert!(shorter.is_ok(), "{name}: {under}: {shorter:?}");
            assert!(decode(&make(40_000), 64).is_err(), "{name}: 40000");
        }
    }

    #[test]
    fn a_style_sheet_cannot_hide_a_long_chain() {
        for property in ["fill", "filter", "marker-start"] {
            // A short one renders, so the style sheet is read the way `usvg` reads it.
            let short = decode(&split_style_chain(50, property), 64).map(|_| ());
            assert!(short.is_ok(), "{property}: {short:?}");
            for n in [20_000, 100_000] {
                let error = refused(&split_style_chain(n, property), 64);
                assert!(error.contains("too"), "{property} {n}: {error}");
            }
        }
    }

    /// `usvg` cuts the reference that closes a cycle, so a definition is entered once in a
    /// chain. The limits count on it.
    #[test]
    fn reference_cycles_end() {
        for make in [patterns, clip_paths, masks, filters, markers] {
            let data = String::from_utf8(make(3)).expect("utf8");
            // Point the last link back at the first.
            let last = data.rfind("id=\"a2\"").expect("last link");
            let (before, after) = data.split_at(last);
            let after = after
                .replacen("fill=\"red\"", "fill=\"url(#a0)\"", 1)
                .replacen(
                    "id=\"a2\" >",
                    "id=\"a2\" clip-path=\"url(#a0)\" mask=\"url(#a0)\">",
                    1,
                )
                .replacen(
                    "height=\"100\" />",
                    "height=\"100\" filter=\"url(#a0)\"/>",
                    1,
                )
                .replacen(
                    "stroke=\"red\" />",
                    "stroke=\"red\" marker-start=\"url(#a0)\"/>",
                    1,
                );
            assert!(after.contains("url(#a0)"), "no cycle made: {after}");
            assert!(decode(format!("{before}{after}").as_bytes(), 64).is_ok());
        }
    }

    #[test]
    fn several_pictures_render_at_once() {
        std::thread::scope(|scope| {
            let workers: Vec<_> = (0..32)
                .map(|_| scope.spawn(|| decode(&patterns(500), 64).map(|_| ())))
                .collect();
            for worker in workers {
                assert!(worker.join().expect("join").is_ok());
            }
        });
    }

    #[test]
    fn many_references_side_by_side_render() {
        let body: String = (0..5000)
            .map(|i| {
                format!(
                    "<clipPath id=\"c{i}\"><rect width=\"9\" height=\"9\"/></clipPath>\
                     <rect width=\"9\" height=\"9\" fill=\"#f00\" clip-path=\"url(#c{i})\"/>"
                )
            })
            .collect();
        let pixels = decode(&svg(100, 100, &body), RENDER_LONG_EDGE).expect("decode");
        assert_eq!(pixel(&pixels, 100, 100), RED);
    }

    /// An arrowhead is a path: a rule for every path makes a cycle, which `usvg` cuts.
    #[test]
    fn a_style_rule_that_refers_to_itself_renders() {
        let body = "<style>path{marker-end:url(#m)}</style>\
                    <marker id=\"m\"><path d=\"M0 0L1 1\"/></marker><path d=\"M0 0L9 9\"/>";
        assert!(decode(&svg(10, 10, body), 64).is_ok());
    }

    #[test]
    fn what_would_take_too_much_memory_or_time_is_refused() {
        // Ten copies of ten copies, nine times over.
        let copies: String = (1..10)
            .map(|i| {
                let uses = format!("<use href=\"#l{}\"/>", i - 1).repeat(10);
                format!("<g id=\"l{i}\">{uses}</g>")
            })
            .collect();
        let body = format!("<defs><rect id=\"l0\"/>{copies}</defs><use href=\"#l9\"/>");
        assert!(refused(&svg(9, 9, &body), 64).contains("too"));

        let tile = "<pattern id=\"p\" width=\"100000\" height=\"100000\" \
                    patternUnits=\"userSpaceOnUse\"><rect width=\"1\" height=\"1\"/></pattern>\
                    <rect width=\"9\" height=\"9\" fill=\"url(#p)\"/>";
        assert!(refused(&svg(9, 9, tile), 64).contains("too large"));

        let layers = nested(40, "<g opacity=\".9\">", &format!("{SQUARE}/>"), "</g>");
        assert!(refused(&layers, RENDER_LONG_EDGE).contains("too large"));
    }

    /// `usvg` copies a marker's content for every use: 40 million rectangles here.
    #[test]
    fn a_marker_copied_too_often_is_refused() {
        let marker = "<rect width=\"1\" height=\"1\"/>".repeat(10_000);
        for user in [
            "<path d=\"M0 0h1\" marker-start=\"url(#m)\"/>",
            "<rect width=\"1\" height=\"1\" marker=\"url(#m)\"/>",
        ] {
            let body = format!("<marker id=\"m\">{marker}</marker>{}", user.repeat(4000));
            assert!(refused(&svg(9, 9, &body), 64).contains("too many elements"));
        }
    }

    /// Context paint brings a deep marker up again after each pattern, however it is spelled.
    #[test]
    fn markers_after_every_pattern_are_counted() {
        let deep = |fill: &str| {
            let inner = format!(
                "{}<path d=\"M0 0h1\" fill=\"{fill}\"/>{}",
                "<g>".repeat(1000),
                "</g>".repeat(1000)
            );
            format!(
                "{}<marker id=\"m\">{inner}</marker>",
                "<pattern id=\"p\"/>".repeat(40)
            )
        };
        for fill in ["context-fill", "context&#45;fill"] {
            assert!(refused(&svg(9, 9, &deep(fill)), 64).contains("deeply"));
        }
    }

    /// `inherit` copies a group's clip path to every element in it, however it is spelled.
    #[test]
    fn inherited_clip_paths_are_counted() {
        let clip = "<rect width=\"1\" height=\"1\"/>".repeat(2000);
        for word in ["inherit", "inh&#101;rit"] {
            let users = format!("<rect width=\"1\" height=\"1\" clip-path=\"{word}\"/>");
            let body = format!(
                "<clipPath id=\"c\">{clip}</clipPath><g clip-path=\"url(#c)\">{}</g>",
                users.repeat(1000)
            );
            assert!(refused(&svg(9, 9, &body), 64).contains("too many elements"));
        }
    }

    #[test]
    fn many_paths_with_a_small_marker_render() {
        let body = format!(
            "<marker id=\"m\"><path d=\"M0 0L1 1\"/></marker>{}",
            "<path d=\"M0 0L9 9 5 5\" stroke=\"red\" marker-end=\"url(#m)\"/>".repeat(5000)
        );
        assert!(decode(&svg(100, 100, &body), 64).is_ok());
    }

    #[test]
    fn a_gzip_bomb_is_refused() {
        let mut packer = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::best());
        let spaces = vec![b' '; 1 << 20];
        for _ in 0..600 {
            packer.write_all(&spaces).expect("pack");
        }
        let bomb = packer.finish().expect("pack");
        assert!(refused(&bomb, 64).contains("64 MB"));
        let inside = image(&data_url("image/svg+xml", &bomb));
        assert!(refused(&inside, 64).contains("64 MB"));
    }

    #[test]
    fn svgs_in_data_urls_have_limits_too() {
        let deep = image(&data_url("image/svg+xml", &clip_paths(20_000)));
        assert!(refused(&deep, 64).contains("deeply"));
        // Each within the levels, together beyond them.
        let inside = data_url("image/svg+xml", &clip_paths(10_000));
        let outer = chain(
            10_000,
            |i, _| format!("<clipPath id=\"b{i}\">{SQUARE}/></clipPath>"),
            &format!("<image href=\"{inside}\" width=\"9\" height=\"9\"/>"),
        );
        assert!(refused(&outer, 64).contains("deeply"));
        let mut data = svg(8, 8, "");
        for _ in 0..=MAX_NESTING {
            data = image(&data_url("image/svg+xml", &data));
        }
        assert!(refused(&data, 8).contains("inside each other"));
    }

    #[test]
    fn broken_files_are_errors() {
        assert!(decode(b"", 8).is_err());
        assert!(decode(b"<svg", 8).is_err());
        assert!(decode(&[0x1F, 0x8B, 0, 1, 2], 8).is_err());
    }
}
