//! Small offline fixtures for level previews and the clipboard compositor.
use base64::{Engine, engine::general_purpose::STANDARD};
use resvg::{tiny_skia, usvg};

fn image(width: u32, height: u32, body: &str) -> String {
    let svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}">{body}</svg>"#
    );
    let tree = usvg::Tree::from_str(&svg, &usvg::Options::default()).unwrap();
    let mut pixmap = tiny_skia::Pixmap::new(width, height).unwrap();
    resvg::render(&tree, tiny_skia::Transform::default(), &mut pixmap.as_mut());
    format!(
        "data:image/png;base64,{}",
        STANDARD.encode(pixmap.encode_png().unwrap())
    )
}

pub(super) fn overview() -> String {
    image(
        480,
        270,
        r##"
        <defs>
          <pattern id="floor" width="34" height="34" patternUnits="userSpaceOnUse">
            <rect width="34" height="34" fill="#e6f5ff"/>
            <path d="M0 0H34V34" fill="none" stroke="#c4def0" stroke-width="3"/>
          </pattern>
          <pattern id="worktop" width="34" height="34" patternUnits="userSpaceOnUse">
            <rect width="34" height="34" fill="#955936"/>
            <rect x="1" y="1" width="32" height="30" rx="3" fill="#edb775"/>
            <path d="M5 10H29M5 21H29" stroke="#db9c5e" stroke-width="2"/>
          </pattern>
          <g id="hob">
            <rect width="34" height="34" rx="4" fill="#35465f"/>
            <circle cx="17" cy="17" r="12" fill="#16293a" stroke="#c1d2d8" stroke-width="3"/>
            <circle cx="17" cy="17" r="7" fill="#ff8460"/>
          </g>
        </defs>
        <rect width="480" height="270" rx="18" fill="#5e9cca"/>
        <rect x="24" y="22" width="432" height="228" rx="15" fill="#a1d3f1"/>
        <rect x="34" y="34" width="408" height="204" rx="7" fill="url(#floor)"/>
        <path d="M34 34h408v68h-34V68H68v34H34zM34 170h34v34h340v-34h34v68H34zM136 102h68v34h-68zM272 136h68v34h-68z" fill="url(#worktop)"/>
        <use href="#hob" x="102" y="34"/><use href="#hob" x="136" y="34"/>
        <use href="#hob" x="340" y="204"/><use href="#hob" x="306" y="204"/>
        <g fill="white" stroke="#9abfda" stroke-width="3">
          <circle cx="289" cy="51" r="13"/><circle cx="323" cy="51" r="13"/>
          <circle cx="153" cy="221" r="13"/><circle cx="187" cy="221" r="13"/>
        </g>
        <g stroke="#fff" stroke-width="4">
          <circle cx="188" cy="157" r="13" fill="#427fe0"/>
          <circle cx="289" cy="112" r="13" fill="#ef5d49"/>
        </g>
        <rect x="34" y="85" width="34" height="101" rx="6" fill="#7993a7"/>
        <rect x="39" y="90" width="24" height="91" rx="5" fill="#aec7d9"/>
        <rect x="408" y="85" width="34" height="101" rx="6" fill="#608985"/>
        <path d="M417 108l9-8 9 8m-18 31l9-8 9 8m-18 31l9-8 9 8" fill="none" stroke="#bdf8da" stroke-width="4"/>
    "##,
    )
}

pub(super) fn dish(soup: bool) -> String {
    let food = if soup {
        r##"<circle cx="48" cy="48" r="31" fill="#ff8d3c"/>
        <path d="M29 41q18-25 35 0t-27 17q-6-12 12-16" fill="none" stroke="#ffd790" stroke-width="5" stroke-linecap="round"/>"##
    } else {
        r##"<g fill="#5cba4f" stroke="#398e37" stroke-width="2">
          <circle cx="38" cy="33" r="15"/><circle cx="58" cy="37" r="16"/>
          <circle cx="33" cy="56" r="17"/><circle cx="58" cy="60" r="16"/>
        </g>
        <g fill="#f96342"><circle cx="42" cy="31" r="8"/><circle cx="62" cy="54" r="9"/><circle cx="37" cy="59" r="8"/></g>
        <circle cx="47" cy="47" r="9" fill="#ebffc2" stroke="#459f42" stroke-width="4"/>"##
    };
    image(
        96,
        96,
        &format!(
            r##"<circle cx="48" cy="49" r="44" fill="white" stroke="#a1bacd" stroke-width="4"/>{food}"##
        ),
    )
}
