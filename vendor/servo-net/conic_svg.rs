// usvg skips foreignObject. Support a small, otherwise empty HTML box
// painted by a centered conic gradient. Never execute or load HTML content.
use base64::{Engine, engine::general_purpose::STANDARD};
use resvg::{
    tiny_skia::Pixmap,
    usvg::roxmltree::{Document, Node},
};

fn property<'a>(style: &'a str, name: &str) -> Option<&'a str> {
    style.split(';').rev().find_map(|s| {
        let (key, value) = s.split_once(':')?;
        (key.trim() == name).then(|| value.trim())
    })
}

fn gradient(value: &str, width: u32, height: u32) -> Option<String> {
    let body = value.strip_prefix("conic-gradient(")?.strip_suffix(')')?;
    let mut stops = Vec::new();
    for token in body.split(',') {
        if stops.len() >= 32 {
            return None;
        }
        let mut parts = token.split_ascii_whitespace();
        let hex = parts.next()?.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let rgb = u32::from_str_radix(hex, 16).ok()?.to_be_bytes();
        let angle = match parts.next() {
            None if stops.is_empty() => 0.,
            None => 360.,
            Some(a) => a.strip_suffix("deg")?.parse::<f32>().ok()?,
        };
        if parts.next().is_some()
            || !(0.0..=360.).contains(&angle)
            || stops.last().is_some_and(|(prev, _)| angle < *prev)
        {
            return None;
        }
        stops.push((angle, rgb));
    }
    if stops.len() < 2 {
        return None;
    }
    let mut map = Pixmap::new(width, height)?;
    for (i, p) in map.data_mut().chunks_exact_mut(4).enumerate() {
        let x = (i as u32 % width) as f32 + 0.5 - width as f32 / 2.;
        let y = (i as u32 / width) as f32 + 0.5 - height as f32 / 2.;
        let angle = x.atan2(-y).to_degrees().rem_euclid(360.);
        let j = stops.partition_point(|(a, _)| *a <= angle);
        let (a, left) = stops[j.saturating_sub(1)];
        let (b, right) = stops[j.min(stops.len() - 1)];
        let t = if b > a { (angle - a) / (b - a) } else { 0. };
        for c in 0..3 {
            p[c] = ((1. - t) * left[c + 1] as f32 + t * right[c + 1] as f32).round() as u8;
        }
        p[3] = 255;
    }
    Some(STANDARD.encode(map.encode_png().ok()?))
}

fn replacement(node: Node<'_, '_>) -> Option<String> {
    let child = node.first_element_child()?;
    if !child.has_tag_name("div")
        || node.children().filter(Node::is_element).count() != 1
        || child.has_children()
        || node.attribute("hidden").is_some()
    {
        return None;
    }
    let style = child.attribute("style")?;
    if property(style, "width") != Some("100%")
        || property(style, "height") != Some("100%")
        || style.split(';').filter(|v| !v.trim().is_empty()).count() != 3
    {
        return None;
    }
    let value = property(style, "background").or_else(|| property(style, "background-image"))?;
    let mut attrs = String::new();
    for attr in node.attributes() {
        if !matches!(
            attr.name(),
            "width"
                | "height"
                | "transform"
                | "x"
                | "y"
                | "style"
                | "filter"
                | "clip-path"
                | "opacity"
                | "mask"
        ) || attr.namespace().is_some()
        {
            return None;
        }
        attrs.push_str(&format!(
            " {}=\"{}\"",
            attr.name(),
            attr.value()
                .replace('&', "&amp;")
                .replace('"', "&quot;")
                .replace('<', "&lt;")
        ));
    }
    let dimension = |name: &str| {
        node.attribute(name)?
            .parse::<u32>()
            .ok()
            .filter(|v| (1..=256).contains(v))
    };
    let data = gradient(value, dimension("width")? * 2, dimension("height")? * 2)?;
    Some(format!(
        r#"<image xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink"{attrs} xlink:href="data:image/png;base64,{data}"/>"#
    ))
}

pub(super) fn expand(text: &str, xml: &Document<'_>) -> Option<String> {
    if text.len() > 131072 || !text.contains("conic-gradient(") || text.contains("<!DOCTYPE") {
        return None;
    }
    let mut output = String::new();
    let mut pos = 0;
    for node in xml
        .descendants()
        .filter(|n| n.has_tag_name(("http://www.w3.org/2000/svg", "foreignObject")))
        .take(4)
    {
        let Some(image) = replacement(node) else {
            continue;
        };
        output.push_str(text.get(pos..node.range().start)?);
        output.push_str(&image);
        pos = node.range().end;
    }
    if pos == 0 {
        return None;
    }
    output.push_str(text.get(pos..)?);
    Some(output)
}
