//! Bounds on what an SVG may ask of `usvg` and `resvg`. Both recurse and allocate as the file
//! tells them to, and neither a stack overflow nor a failed allocation can be caught.
//!
//! [`Budget::admit`] reads the XML before `usvg` sees it. It bounds the recursion by counting
//! what could be on the stack at once, whatever refers to what, and bounds how much `usvg`
//! copies. [`check_rendering`] walks the parsed tree and bounds the pixels `resvg` would work on.

use std::borrow::Cow;
use std::collections::HashMap;
use std::io::Read;

use resvg::usvg::filtra_types::Primitive;
use resvg::{tiny_skia, usvg};

use super::MediaError;

/// The largest SVG, unpacked, including the SVGs inside its data URLs.
pub const MAX_BYTES: usize = 64 << 20;
/// The stack of the thread that parses, renders and drops a picture. Windows only reserves it;
/// memory is used as far as a picture recurses.
pub const STACK_BYTES: usize = 512 << 20;
/// What `usvg` and `resvg` may need for one level of nested elements. The most measured in a
/// release build is 2.9 KiB (`<svg>` in `<svg>`).
const LEVEL_BYTES: usize = 4 << 10;
/// The most levels, a quarter of the stack: 32768.
const MAX_LEVELS: u64 = (STACK_BYTES / 4 / LEVEL_BYTES) as u64;
/// The elements `usvg` and `resvg` recurse into when something refers to them.
const DEFINITIONS: [&str; 5] = ["clipPath", "filter", "marker", "mask", "pattern"];
/// The most nodes `usvg` may build, counting every copy it makes of what `<use>`, a marker or a
/// pattern points to; [`POINTS_PER_NODE`] path points count as one. A release build needs
/// under 0.9 KiB a node, so this stays below 1 GB.
const MAX_NODES: u64 = 1_000_000;
/// A path point takes about 14 bytes.
const POINTS_PER_NODE: u64 = 64;
/// The most elements and path points to draw, counting each use of a referenced one.
const MAX_COST: u64 = 50_000_000;
/// The most pixels of layers and tiles held at once, 4 bytes each.
const MAX_LIVE_PIXELS: f64 = (256 << 20) as f64;
/// The most pixels of layers and tiles drawn for one picture.
const MAX_TOTAL_PIXELS: f64 = 4e9;

fn too_complex(what: &str) -> MediaError {
    MediaError::new(format!("SVG is too complex to show: {what}"))
}

/// What the documents of one file, the outer one and those in data URLs, have used up.
#[derive(Default)]
pub struct Budget {
    bytes: usize,
    nodes: u64,
    cost: u64,
    /// The levels of the documents being parsed, each inside the one before.
    levels: u64,
}

impl Budget {
    /// The text of an SVG, unpacked if gzipped, when it stays within the limits, and the levels
    /// it holds until [`Budget::release`].
    pub fn admit<'a>(&mut self, data: &'a [u8]) -> Result<(Cow<'a, str>, u64), MediaError> {
        let room = MAX_BYTES - self.bytes;
        let data = if data.starts_with(&[0x1F, 0x8B]) {
            let mut unpacked = Vec::new();
            flate2::read::GzDecoder::new(data)
                .take(room as u64 + 1)
                .read_to_end(&mut unpacked)?;
            Cow::Owned(unpacked)
        } else {
            Cow::Borrowed(data)
        };
        if data.len() > room {
            return Err(too_complex("over 64 MB"));
        }
        self.bytes += data.len();
        let utf8_error = |_| MediaError::new("SVG is not UTF-8 text");
        let text = match data {
            Cow::Borrowed(data) => Cow::Borrowed(std::str::from_utf8(data).map_err(utf8_error)?),
            Cow::Owned(data) => {
                Cow::Owned(String::from_utf8(data).map_err(|error| utf8_error(error.utf8_error()))?)
            }
        };
        let measured = measure(&text, MAX_LEVELS - self.levels)?;
        self.levels += measured.levels;
        self.nodes = self.nodes.saturating_add(measured.size.nodes);
        self.cost = self.cost.saturating_add(measured.size.cost);
        if self.nodes > MAX_NODES {
            Err(too_complex("too many elements"))
        } else if self.cost > MAX_COST {
            Err(too_complex("too much to draw"))
        } else {
            Ok((text, measured.levels))
        }
    }

    /// Gives back the levels of a document `usvg` is done parsing.
    pub fn release(&mut self, levels: u64) {
        self.levels -= levels;
    }
}

struct Measured {
    levels: u64,
    size: Size,
}

/// Upper bounds for an element with everything below it and everything it refers to.
#[derive(Clone, Copy, Default)]
struct Size {
    /// Elements nested in each other, through `<use>` and `<feImage>` too.
    height: u64,
    elements: u64,
    points: u64,
    /// What `usvg` builds, see [`MAX_NODES`].
    nodes: u64,
    cost: u64,
}

/// How one node of the reference graph leads to another.
#[derive(Clone, Copy, PartialEq)]
enum Link {
    Child,
    /// From an id to one of the elements carrying it.
    Id,
    /// `<use>` and `<feImage>`, which copy what they point to.
    Copy,
    /// A reference drawn once for the element.
    Once,
    /// A paint, which every shape below the element inherits.
    Paint,
    /// A marker, drawn at every point of every path below the element.
    Marker,
}

/// Elements first, then one node for each id that is referred to.
struct Graph<'a> {
    ids: HashMap<&'a str, Vec<usize>>,
    id_nodes: HashMap<&'a str, usize>,
    links: Vec<Vec<(usize, Link)>>,
    /// Points of an element's own path, `None` for the node of an id.
    points: Vec<Option<u64>>,
}

impl<'a> Graph<'a> {
    fn link_id(&mut self, from: usize, id: &str, link: Link) {
        let Some((&id, carriers)) = self.ids.get_key_value(id) else {
            return;
        };
        let node = match self.id_nodes.get(id) {
            Some(&node) => node,
            None => {
                let node = self.links.len();
                self.links
                    .push(carriers.iter().map(|&to| (to, Link::Id)).collect());
                self.points.push(None);
                self.id_nodes.insert(id, node);
                node
            }
        };
        self.links[from].push((node, link));
    }

    /// Records the `url(#id)` references in the value of the property `name`.
    fn property(&mut self, from: usize, name: &str, value: &str, inherit: bool) {
        let link = match name {
            "fill" | "stroke" => Link::Paint,
            // One at each end of a path, or one at every point of it.
            "marker-start" | "marker-end" => Link::Paint,
            "marker" | "marker-mid" => Link::Marker,
            "clip-path" | "mask" | "filter" if inherit => Link::Paint,
            "clip-path" | "mask" | "filter" => Link::Once,
            _ => return,
        };
        for after in value.split("url(").skip(1) {
            let target = after.trim_start_matches([' ', '\t', '\r', '\n', '"', '\'']);
            if let Some(target) = target.strip_prefix('#') {
                let end = target.find([')', '"', '\'']).unwrap_or(target.len());
                self.link_id(from, target[..end].trim(), link);
            }
        }
    }
}

/// An element as the style sheet's selectors see it, matching the way `usvg` does.
struct Selected<'a, 'input>(roxmltree::Node<'a, 'input>);

impl simplecss::Element for Selected<'_, '_> {
    fn parent_element(&self) -> Option<Self> {
        self.0.parent_element().map(Selected)
    }

    fn prev_sibling_element(&self) -> Option<Self> {
        self.0.prev_sibling_element().map(Selected)
    }

    fn has_local_name(&self, name: &str) -> bool {
        self.0.tag_name().name() == name
    }

    fn attribute_matches(&self, name: &str, operator: simplecss::AttributeOperator<'_>) -> bool {
        self.0
            .attribute(name)
            .is_some_and(|value| operator.matches(value))
    }

    fn pseudo_class_matches(&self, class: simplecss::PseudoClass<'_>) -> bool {
        matches!(class, simplecss::PseudoClass::FirstChild) && self.prev_sibling_element().is_none()
    }
}

/// The bounds of the whole document, refusing one with more than `room` levels.
fn measure(text: &str, room: u64) -> Result<Measured, MediaError> {
    let options = roxmltree::ParsingOptions {
        allow_dtd: true,
        ..Default::default()
    };
    let xml = roxmltree::Document::parse_with_options(text, options)
        .map_err(|error| MediaError::new(format!("SVG: {error}")))?;
    let elements: Vec<_> = xml.descendants().filter(|node| node.is_element()).collect();
    let index: HashMap<_, _> = elements
        .iter()
        .enumerate()
        .map(|(i, node)| (node.id(), i))
        .collect();

    let mut graph = Graph {
        ids: HashMap::new(),
        id_nodes: HashMap::new(),
        links: vec![Vec::new(); elements.len()],
        points: Vec::with_capacity(elements.len()),
    };
    for (i, node) in elements.iter().enumerate() {
        if let Some(id) = node.attribute("id") {
            graph.ids.entry(id).or_default().push(i);
        }
        let path = node.attribute("d").or_else(|| node.attribute("points"));
        // Markers go on the other shapes too, which have at most this many points.
        let of_shape = match node.tag_name().name() {
            "rect" | "circle" | "ellipse" | "line" => 10,
            _ => 0,
        };
        graph.points.push(Some(path.map_or(of_shape, count_points)));
    }
    // First only what the XML itself says: children and copies.
    for (i, &node) in elements.iter().enumerate() {
        for child in node.children().filter(|child| child.is_element()) {
            if let Some(&to) = index.get(&child.id()) {
                graph.links[i].push((to, Link::Child));
            }
        }
        if matches!(node.tag_name().name(), "use" | "feImage") {
            for attribute in node.attributes().filter(|a| a.name() == "href") {
                if let Some(id) = attribute.value().trim().strip_prefix('#') {
                    graph.link_id(i, id, Link::Copy);
                }
            }
        }
    }
    let levels = levels(&elements, &evaluate(&graph));
    if levels > room {
        return Err(too_complex("nested too deeply or too many definitions"));
    }

    // Then every other reference, for how often things are drawn. Each `<style>` is read on
    // its own, as `usvg` does: an open comment ends with its element.
    let styles: Vec<String> = xml
        .descendants()
        .filter(|node| node.has_tag_name("style"))
        .filter(|node| {
            node.attribute("type")
                .is_none_or(|kind| kind.is_empty() || kind.eq_ignore_ascii_case("text/css"))
        })
        .map(|node| {
            node.children()
                .filter(|child| child.is_text())
                .filter_map(|child| child.text())
                .collect()
        })
        .collect();
    let mut sheet = simplecss::StyleSheet::new();
    for style in &styles {
        sheet.parse_more(style);
    }
    // `inherit` hands a clip path, mask or filter down like a paint. Looked for in the values
    // as parsed: the text may spell it with character references.
    let inherit = elements
        .iter()
        .flat_map(|node| node.attributes())
        .map(|attribute| attribute.value())
        .chain(
            sheet
                .rules
                .iter()
                .flat_map(|rule| rule.declarations.iter().map(|d| d.value)),
        )
        .any(|value| value.contains("inherit"));
    sheet
        .rules
        .retain(|rule| rule.declarations.iter().any(|d| d.value.contains("url(")));
    for (i, &node) in elements.iter().enumerate() {
        let tag = node.tag_name().name();
        for attribute in node.attributes() {
            let (name, value) = (attribute.name(), attribute.value());
            match name {
                // `<a>` and `<image>` links are not followed into the document.
                "href" if !matches!(tag, "a" | "image" | "use" | "feImage") => {
                    if let Some(id) = value.trim().strip_prefix('#') {
                        graph.link_id(i, id, Link::Once);
                    }
                }
                "style" => {
                    for declaration in simplecss::DeclarationTokenizer::from(value) {
                        graph.property(i, declaration.name, declaration.value, inherit);
                    }
                }
                _ => graph.property(i, name, value, inherit),
            }
        }
        for rule in &sheet.rules {
            if rule.selector.matches(&Selected(node)) {
                for declaration in &rule.declarations {
                    graph.property(i, declaration.name, declaration.value, inherit);
                }
            }
        }
    }
    let size = evaluate(&graph).first().copied().unwrap_or_default();
    Ok(Measured { levels, size })
}

/// The most elements that can be on the stack at once: the document's own nesting and, as
/// `usvg` cuts reference cycles and so enters each definition once in a chain, the nesting of
/// every definition. A marker painted with `context-fill` or `context-stroke` can come up
/// again after each pattern, so every marker is counted once more for each of them.
/// `sizes` are those of the XML alone, elements first.
fn levels(elements: &[roxmltree::Node<'_, '_>], sizes: &[Size]) -> u64 {
    let (mut definitions, mut markers, mut patterns) = (0u64, 0u64, 0u64);
    for (node, size) in elements.iter().zip(sizes) {
        let tag = node.tag_name().name();
        if DEFINITIONS.contains(&tag) {
            definitions = definitions.saturating_add(size.height);
        }
        if tag == "marker" {
            markers = markers.saturating_add(size.height);
        }
        patterns += u64::from(tag == "pattern");
    }
    let document = sizes.first().map_or(0, |size| size.height);
    document
        .saturating_add(definitions)
        .saturating_add(markers.saturating_mul(patterns))
}

/// The points of a path, at most: every number or command letter in its data.
fn count_points(data: &str) -> u64 {
    let mut count = 0;
    let (mut in_number, mut dotted) = (false, false);
    for byte in data.bytes() {
        let digit = byte.is_ascii_digit() || byte == b'.';
        // A second point starts the next number: `.5.5` is two.
        let starts = digit && (!in_number || (byte == b'.' && dotted));
        if starts || byte.is_ascii_alphabetic() {
            count += 1;
        }
        dotted = byte == b'.' || (dotted && digit && !starts);
        in_number = digit;
    }
    count
}

/// The bounds of every node, by node. Strongly connected components, found with Tarjan's
/// algorithm without recursion, come out after everything they lead to; a reference cycle
/// counts as one long chain of its members.
fn evaluate(graph: &Graph<'_>) -> Vec<Size> {
    const UNSEEN: usize = usize::MAX;
    let count = graph.links.len();
    let mut order = vec![UNSEEN; count];
    let mut low = vec![0; count];
    let mut component = vec![UNSEEN; count];
    let mut sizes: Vec<Size> = Vec::new();
    let mut open = Vec::new();
    let mut path: Vec<(usize, usize)> = vec![(0, 0)];
    let mut seen = 0;
    while let Some(&(node, next)) = path.last() {
        if next == 0 && order[node] == UNSEEN {
            order[node] = seen;
            low[node] = seen;
            seen += 1;
            open.push(node);
        }
        if let Some(&(to, _)) = graph.links.get(node).and_then(|links| links.get(next)) {
            if let Some(top) = path.last_mut() {
                top.1 += 1;
            }
            if order[to] == UNSEEN {
                path.push((to, 0));
            } else if component[to] == UNSEEN {
                low[node] = low[node].min(order[to]);
            }
            continue;
        }
        path.pop();
        if let Some(&(parent, _)) = path.last() {
            low[parent] = low[parent].min(low[node]);
        }
        if low[node] == order[node] {
            let start = open.iter().rposition(|&member| member == node).unwrap_or(0);
            let members = open.split_off(start);
            for &member in &members {
                component[member] = sizes.len();
            }
            sizes.push(component_size(graph, &members, &component, &sizes));
        }
    }
    component
        .iter()
        .map(|&of| sizes.get(of).copied().unwrap_or_default())
        .collect()
}

fn component_size(
    graph: &Graph<'_>,
    members: &[usize],
    component: &[usize],
    sizes: &[Size],
) -> Size {
    let own = component[members[0]];
    let outward = || {
        members
            .iter()
            .flat_map(|&member| &graph.links[member])
            .filter(|&&(to, _)| component[to] != own)
            .map(|&(to, link)| (sizes[component[to]], link))
    };
    let real = members.iter().filter_map(|&member| graph.points[member]);
    let mut size = Size::default();
    let elements = real.clone().count() as u64;
    let points: u64 = real.sum();
    let (mut below, mut named) = (0, Size::default());
    size.elements = elements;
    size.points = points;
    for (to, link) in outward() {
        if matches!(link, Link::Child | Link::Id | Link::Copy) {
            below = below.max(to.height);
        }
        match link {
            Link::Child | Link::Copy => {
                size.elements = size.elements.saturating_add(to.elements);
                size.points = size.points.saturating_add(to.points);
            }
            Link::Id => {
                named.elements = named.elements.max(to.elements);
                named.points = named.points.max(to.points);
                named.nodes = named.nodes.max(to.nodes);
                named.cost = named.cost.max(to.cost);
            }
            Link::Once | Link::Paint | Link::Marker => {}
        }
    }
    size.height = elements + below;
    size.elements = size.elements.saturating_add(named.elements);
    size.points = size.points.saturating_add(named.points);
    size.nodes = (elements + points / POINTS_PER_NODE).saturating_add(named.nodes);
    size.cost = (elements + points).saturating_add(named.cost);
    for (to, link) in outward() {
        let times = match link {
            Link::Child | Link::Copy | Link::Once => 1,
            Link::Paint => size.elements.max(1),
            Link::Marker => size.points,
            Link::Id => 0,
        };
        size.nodes = size.nodes.saturating_add(to.nodes.saturating_mul(times));
        size.cost = size.cost.saturating_add(to.cost.saturating_mul(times));
    }
    size
}

/// Refuses a tree whose layers and pattern tiles would be too large for `resvg`, walking it the
/// way `resvg` draws it: a failed pixel allocation would end the process.
pub fn check_rendering(
    tree: &usvg::Tree,
    transform: tiny_skia::Transform,
    canvas: [u32; 2],
) -> Result<(), MediaError> {
    let canvas = f64::from(canvas[0]) * f64::from(canvas[1]);
    let mut pixels = Pixels {
        live: 0.0,
        total: 0.0,
    };
    pixels.group(tree.root(), transform, canvas)
}

struct Pixels {
    live: f64,
    total: f64,
}

impl Pixels {
    fn draw(&mut self, area: f64) -> Result<(), MediaError> {
        self.total += area;
        if self.live + area > MAX_LIVE_PIXELS {
            Err(too_complex("layers or patterns too large"))
        } else if self.total > MAX_TOTAL_PIXELS {
            Err(too_complex("too much to draw"))
        } else {
            Ok(())
        }
    }

    /// Does `inside` while a buffer of `area` pixels is held.
    fn holding(
        &mut self,
        area: f64,
        inside: impl FnOnce(&mut Self) -> Result<(), MediaError>,
    ) -> Result<(), MediaError> {
        self.draw(area)?;
        self.live += area;
        let done = inside(self);
        self.live -= area;
        done
    }

    /// Draws `group` into a buffer of its own.
    fn buffer(
        &mut self,
        area: f64,
        group: &usvg::Group,
        transform: tiny_skia::Transform,
    ) -> Result<(), MediaError> {
        self.holding(area, |pixels| pixels.group(group, transform, area))
    }

    fn group(
        &mut self,
        group: &usvg::Group,
        transform: tiny_skia::Transform,
        canvas: f64,
    ) -> Result<(), MediaError> {
        for node in group.children() {
            match node {
                usvg::Node::Group(group) => {
                    let transform = transform.pre_concat(group.transform());
                    if group.should_isolate() {
                        self.layer(group, transform, canvas)?;
                    } else {
                        self.group(group, transform, canvas)?;
                    }
                }
                usvg::Node::Path(path) => {
                    let fill = path.fill().map(|fill| fill.paint());
                    let stroke = path.stroke().map(|stroke| stroke.paint());
                    for paint in [fill, stroke].into_iter().flatten() {
                        if let usvg::Paint::Pattern(pattern) = paint {
                            self.pattern(pattern, transform)?;
                        }
                    }
                }
                usvg::Node::Image(image) => match image.kind() {
                    usvg::ImageKind::SVG(tree) => {
                        let scale = tiny_skia::Transform::from_scale(
                            image.size().width() / tree.size().width(),
                            image.size().height() / tree.size().height(),
                        );
                        self.group(tree.root(), transform.pre_concat(scale), canvas)?;
                    }
                    usvg::ImageKind::JPEG(data)
                    | usvg::ImageKind::PNG(data)
                    | usvg::ImageKind::GIF(data)
                    | usvg::ImageKind::WEBP(data) => {
                        let size = image::ImageReader::new(std::io::Cursor::new(data.as_slice()))
                            .with_guessed_format()?
                            .into_dimensions();
                        // A picture that cannot be read is not drawn.
                        if let Ok((width, height)) = size {
                            self.draw(f64::from(width) * f64::from(height))?;
                        }
                    }
                },
                usvg::Node::Text(text) => self.group(text.flattened(), transform, canvas)?,
            }
        }
        Ok(())
    }

    fn layer(
        &mut self,
        group: &usvg::Group,
        transform: tiny_skia::Transform,
        canvas: f64,
    ) -> Result<(), MediaError> {
        let Some(bounds) = group
            .layer_bounding_box()
            .and_then(|bounds| bounds.transform(transform))
        else {
            return Ok(());
        };
        // `resvg` lets a filtered layer reach beyond the canvas, up to about four times it.
        let limit = if group.filters().is_empty() {
            canvas
        } else {
            canvas * 4.0
        };
        let area = (f64::from(bounds.width()) * f64::from(bounds.height())).min(limit);
        self.holding(area, |pixels| pixels.layer_content(group, transform, area))
    }

    fn layer_content(
        &mut self,
        group: &usvg::Group,
        transform: tiny_skia::Transform,
        area: f64,
    ) -> Result<(), MediaError> {
        self.group(group, transform, area)?;
        let scale = transform.get_scale();
        // Every primitive's result is kept until the filter is done.
        let mut results = 0.0;
        for node in group.filters().iter().flat_map(|f| f.nodes()) {
            let work = match &node.primitive {
                Primitive::Morphology(m) => {
                    let x = f64::from(m.radius_x * scale.0) * 2.0;
                    let y = f64::from(m.radius_y * scale.1) * 2.0;
                    (x * y).max(1.0)
                }
                Primitive::ConvolveMatrix(c) => f64::from(c.order_x) * f64::from(c.order_y),
                Primitive::Turbulence(t) => f64::from(t.num_octaves.max(1)),
                Primitive::Image(root) => {
                    self.buffer(area, root, transform)?;
                    1.0
                }
                _ => 1.0,
            };
            self.total += area * (work - 1.0);
            self.draw(area)?;
            self.live += area;
            results += area;
        }
        self.live -= results;
        if let Some(clip) = group.clip_path() {
            self.clip(clip, transform, area)?;
        }
        if let Some(mask) = group.mask() {
            self.mask(mask, transform, area)?;
        }
        Ok(())
    }

    fn clip(
        &mut self,
        clip: &usvg::ClipPath,
        transform: tiny_skia::Transform,
        area: f64,
    ) -> Result<(), MediaError> {
        let inner = transform.pre_concat(clip.transform());
        self.buffer(area, clip.root(), inner)?;
        match clip.clip_path() {
            Some(next) => self.holding(area, |pixels| pixels.clip(next, transform, area)),
            None => Ok(()),
        }
    }

    fn mask(
        &mut self,
        mask: &usvg::Mask,
        transform: tiny_skia::Transform,
        area: f64,
    ) -> Result<(), MediaError> {
        self.buffer(area, mask.root(), transform)?;
        match mask.mask() {
            Some(next) => self.holding(area, |pixels| pixels.mask(next, transform, area)),
            None => Ok(()),
        }
    }

    fn pattern(
        &mut self,
        pattern: &usvg::Pattern,
        transform: tiny_skia::Transform,
    ) -> Result<(), MediaError> {
        let (x, y) = transform.pre_concat(pattern.transform()).get_scale();
        let area = f64::from((pattern.rect().width() * x).round())
            * f64::from((pattern.rect().height() * y).round());
        self.buffer(area, pattern.root(), tiny_skia::Transform::from_scale(x, y))
    }
}
