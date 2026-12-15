use resvg::{tiny_skia, usvg};
use xml5ever::QualName;
use xml5ever::serialize::{Serializer, XmlSerializer};

const SVG: &str = "http://www.w3.org/2000/svg";
const XMLNS: &str = "http://www.w3.org/2000/xmlns/";

#[test]
fn inline_use_keeps_xlink_binding() {
    const XLINK: &str = "http://www.w3.org/1999/xlink";
    for explicit in [false, true] {
        let mut out = Vec::new();
        let mut writer = XmlSerializer::new(&mut out);
        let element = |name: &str| QualName::new(None, SVG.into(), name.into());
        let attr = |name: &str| QualName::new(None, "".into(), name.into());
        let href = QualName::new(Some("xlink".into()), XLINK.into(), "href".into());
        let binding = QualName::new(Some("xmlns".into()), XMLNS.into(), "xlink".into());
        writer
            .start_elem(
                element("svg"),
                [(&attr("viewBox"), "0 0 24 24")].into_iter(),
            )
            .unwrap();
        writer
            .start_elem(element("defs"), std::iter::empty())
            .unwrap();
        writer
            .start_elem(
                element("path"),
                [(&attr("id"), "icon"), (&attr("d"), "M0 0H24V24H0Z")].into_iter(),
            )
            .unwrap();
        writer.end_elem(element("path")).unwrap();
        writer.end_elem(element("defs")).unwrap();
        writer
            .start_elem(
                element("use"),
                [(&href, "#icon"), (&binding, XLINK)]
                    .into_iter()
                    .take(if explicit { 2 } else { 1 }),
            )
            .unwrap();
        writer.end_elem(element("use")).unwrap();
        writer.end_elem(element("svg")).unwrap();
        let xml = String::from_utf8(out).unwrap();
        assert_eq!(xml.matches("xmlns:xlink=").count(), 1, "{xml}");
        let tree = usvg::Tree::from_str(&xml, &usvg::Options::default()).unwrap();
        let mut pixels = tiny_skia::Pixmap::new(24, 24).unwrap();
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixels.as_mut(),
        );
        assert_eq!(pixels.pixel(12, 12).unwrap().alpha(), 255);
    }
}

fn serialize_svg(prefix: Option<&str>, explicit: bool) -> String {
    let mut output = Vec::new();
    let mut writer = XmlSerializer::new(&mut output);
    let root = QualName::new(prefix.map(Into::into), SVG.into(), "svg".into());
    let binding = QualName::new(
        prefix.map(|_| "xmlns".into()),
        XMLNS.into(),
        prefix.unwrap_or("xmlns").into(),
    );
    let view_box = QualName::new(None, "".into(), "viewBox".into());
    let other = QualName::new(Some("xmlns".into()), XMLNS.into(), "extra".into());
    let attrs = [
        (&view_box, "0 0 24 24"),
        (&other, "urn:extra"),
        (&binding, SVG),
    ];
    writer
        .start_elem(
            root.clone(),
            attrs.into_iter().take(if explicit { 3 } else { 2 }),
        )
        .unwrap();
    let path = QualName::new(prefix.map(Into::into), SVG.into(), "path".into());
    let d = QualName::new(None, "".into(), "d".into());
    let fill = QualName::new(None, "".into(), "fill".into());
    writer
        .start_elem(
            path.clone(),
            [(&d, "M0 0H24V24H0Z"), (&fill, "#37a879")].into_iter(),
        )
        .unwrap();
    writer.end_elem(path).unwrap();
    writer.end_elem(root).unwrap();
    String::from_utf8(output).unwrap()
}

#[test]
fn explicit_namespace_keeps_the_same_rendered_pixels() {
    for prefix in [None, Some("s")] {
        let xml = serialize_svg(prefix, true);
        assert_eq!(xml, serialize_svg(prefix, false));
        assert_eq!(xml.matches(SVG).count(), 1);
        assert!(xml.contains("xmlns:extra=\"urn:extra\""));
        let tree = usvg::Tree::from_str(&xml, &usvg::Options::default()).unwrap();
        let mut pixels = tiny_skia::Pixmap::new(24, 24).unwrap();
        resvg::render(
            &tree,
            tiny_skia::Transform::identity(),
            &mut pixels.as_mut(),
        );
        assert!(
            pixels
                .data()
                .as_chunks::<4>()
                .0
                .iter()
                .all(|p| *p == [55, 168, 121, 255])
        );
    }
}
