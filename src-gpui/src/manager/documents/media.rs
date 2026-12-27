//! Inline figures live only as long as their Markdown element. Changing a
//! release, dismissing a dialog or switching themes drops its pending work.
use super::*;
use ::markdown::{ParseOptions, mdast::Node, to_mdast};
use base64::{Engine, engine::general_purpose::STANDARD};
use mermaid_rs_renderer::{RenderOptions, Theme, compute_layout, parse_mermaid_strict, render_svg};
use std::{
    collections::VecDeque,
    hash::{DefaultHasher, Hash, Hasher},
    ops::Range,
};

const MAX_FIGURES: usize = 16;

static PLACEHOLDER: LazyLock<Arc<Image>> = LazyLock::new(|| {
    let svg = br##"<svg xmlns="http://www.w3.org/2000/svg" width="22" height="22" viewBox="0 0 22 22" fill="none" stroke="#8592a6" stroke-width="1.75">
        <rect x="2" y="2" width="18" height="18" rx="3"/>
        <circle cx="8" cy="8" r="2"/>
        <path d="m3 18 5-5 3 3 5-6 4 5"/>
    </svg>"##;
    Arc::new(Image::from_bytes(ImageFormat::Svg, svg.to_vec()))
});

fn diagram(source: &str, dark: bool) -> Option<Vec<u8>> {
    if source.len() > 16 * 1024 || source.lines().count() > 256 {
        return None;
    }
    let graph = parse_mermaid_strict(source).ok()?.graph;
    if graph.nodes.len() > 192 || graph.edges.len() > 384 || graph.subgraphs.len() > 32 {
        return None;
    }
    let mut options = RenderOptions::mermaid_default();
    if dark {
        options.theme = Theme::dark();
    }
    options.layout.fast_text_metrics = true;
    let layout = compute_layout(&graph, &options.theme, &options.layout);
    let svg = render_svg(&layout, &options.theme, &options.layout);
    raster::vector(&svg)
}

#[derive(Default)]
struct Figures {
    body: String,
    images: Arc<HashMap<String, Arc<Image>>>,
    remote: VecDeque<String>,
    loading: bool,
    failed: bool,
}

impl Figures {
    fn origins(&self) -> String {
        let mut hosts = self
            .remote
            .iter()
            .filter_map(|url| url::Url::parse(url).ok()?.host_str().map(str::to_owned))
            .collect::<Vec<_>>();
        hosts.sort();
        hosts.dedup();
        hosts.join(", ")
    }

    fn insert(&mut self, address: String, png: Vec<u8>) {
        Arc::make_mut(&mut self.images)
            .insert(address, Arc::new(Image::from_bytes(ImageFormat::Png, png)));
    }

    fn queue(&mut self, address: &str) -> Option<String> {
        if address.len() > 4096 || !web_link(address) {
            return None;
        }
        let url = url::Url::parse(address).ok()?.to_string();
        if !self.remote.contains(&url) {
            if self.remote.len() >= MAX_FIGURES {
                return None;
            }
            self.remote.push_back(url.clone());
        }
        Some(url)
    }

    fn prepare(source: String, dark: bool) -> Self {
        static HTML_IMAGE: LazyLock<regex::Regex> = LazyLock::new(|| {
            regex::Regex::new(r#"(?i)<img\b[^>]*?\ssrc\s*=\s*(?:"([^"]+)"|'([^']+)')[^>]*>"#)
                .unwrap()
        });
        let mut diagrams = 0;
        let mut result = Self::default();
        let Ok(root) = to_mdast(&source, &ParseOptions::default()) else {
            result.body = source;
            return result;
        };
        let mut nodes = vec![&root];
        let mut definitions = HashMap::new();
        let mut referenced = Vec::new();
        let mut edits: Vec<(Range<usize>, String)> = vec![];
        while let Some(node) = nodes.pop() {
            if let Some(children) = node.children() {
                nodes.extend(children.iter().rev());
            }
            let Some(position) = node.position() else {
                continue;
            };
            let range = position.start.offset..position.end.offset;
            match node {
                Node::Image(image) => {
                    if let Some(url) = result.queue(&image.url) {
                        let alt = image.alt.replace(['[', ']', '\\'], " ");
                        edits.push((range, format!("![{alt}](<{url}>)")));
                    }
                }
                Node::Definition(d) => {
                    definitions.entry(&d.identifier).or_insert(&d.url);
                }
                Node::ImageReference(r) => referenced.push((range, &r.identifier)),
                Node::Html(_) => {
                    // Match the classic reader's quoted <img> sources. Never
                    // retain event attributes or treat code examples as HTML.
                    for captures in HTML_IMAGE.captures_iter(&source[range.clone()]) {
                        let tag = captures.get(0).unwrap();
                        let address = captures
                            .get(1)
                            .or_else(|| captures.get(2))
                            .unwrap()
                            .as_str();
                        if let Some(url) = result.queue(address.trim()) {
                            let at = range.start + tag.start()..range.start + tag.end();
                            edits.push((at, format!("![](<{url}>)")));
                        }
                    }
                }
                Node::Code(code)
                    if code
                        .lang
                        .as_ref()
                        .is_some_and(|s| s.eq_ignore_ascii_case("mermaid"))
                        && diagrams < MAX_FIGURES =>
                {
                    diagrams += 1;
                    // Invalid or unsupported blocks remain readable source.
                    if let Ok(Some(png)) = std::panic::catch_unwind(|| diagram(&code.value, dark)) {
                        let key = format!("oc2-figure://diagram/{}", result.images.len());
                        edits.push((range, format!("![Mermaid]({key})")));
                        result.insert(key, png);
                    }
                }
                _ => {}
            }
        }
        for (range, id) in referenced {
            if let Some(address) = definitions.get(id)
                && let Some(url) = result.queue(address)
            {
                edits.push((range, format!("![](<{url}>)")));
            }
        }
        edits.sort_by_key(|(at, _)| at.start);
        let original = source;
        let mut cursor = 0;
        for (range, replacement) in edits {
            if let Some(before) = original.get(cursor..range.start)
                && original.is_char_boundary(range.end)
            {
                result.body.push_str(before);
                result.body.push_str(&replacement);
                cursor = range.end;
            }
        }
        result.body.push_str(&original[cursor..]);
        result
    }

    // Fetch one at a time. A late reply has only a weak handle to this
    // element and can neither update a new document nor start another fetch.
    fn next(&mut self, ui: &mut Manager, cx: &mut Context<Self>) {
        self.loading = false;
        if ui.updates.locked || ui.onboarding.playing {
            return;
        }
        let Some(url) = self.remote.pop_front() else {
            return;
        };
        self.loading = true;
        let weak = cx.weak_entity();
        ui.call_result(
            "native_document_image",
            json!({"url":url}),
            move |ui, result, _, c| {
                let _ = weak.update(c, |figures, c| {
                    if let Some(png) = result.ok().and_then(|v| STANDARD.decode(text(&v)).ok()) {
                        figures.insert(url, png);
                    } else {
                        figures.failed = true;
                    }
                    figures.next(ui, c);
                    c.notify();
                });
            },
        );
    }

    fn new(source: String, dark: bool, cx: &mut Context<Self>) -> Self {
        let worker = cx
            .background_executor()
            .spawn(async move { Self::prepare(source, dark) });
        cx.spawn(async move |state, cx| {
            let ready = worker.await;
            let _ = state.update(cx, |data, cx| {
                *data = ready;
                cx.notify();
            });
        })
        .detach();
        Self::default()
    }
}

/// What was actually drawn, with no entity, listener or pending image work.
#[derive(Clone, Default)]
pub(in crate::manager) struct DocumentFrame(Rc<std::cell::RefCell<Option<Face>>>);

struct Face {
    source: SharedString,
    images: Arc<HashMap<String, Arc<Image>>>,
    load: Option<(String, String)>,
    loading: bool,
    failed: bool,
}

impl Face {
    fn view(&self, ui: &Manager, live: Option<(WeakEntity<Manager>, WeakEntity<Figures>)>) -> Div {
        let mut display = div().flex().flex_col().gap_2().w_full();
        if self.loading {
            display = display.child(ui.sub("common.loading"));
        } else if let Some((label, origins)) = &self.load {
            let prompt = div()
                .flex()
                .items_center()
                .flex_wrap()
                .gap_2()
                .text_sm()
                .text_color(rgb(ui.palette().accent))
                .child(label.clone())
                .child(ui.sub(origins));
            display = if let Some((manager, target)) = live.clone() {
                display.child(
                    prompt
                        .id("load-images")
                        .role(Role::Button)
                        .aria_label(label.clone())
                        .cursor_pointer()
                        .on_click(move |_, _, c| {
                            c.stop_propagation();
                            let _ = manager.update(c, |ui, c| {
                                let _ = target.update(c, |figures, c| {
                                    if !figures.loading {
                                        figures.next(ui, c);
                                        c.notify();
                                    }
                                });
                            });
                        }),
                )
            } else {
                display.child(prompt)
            };
        }
        if self.failed {
            display = display.child(ui.sub("native.imageUnavailable"));
        }
        let images = self.images.clone();
        let document = TextView::markdown(("document", images.len()), self.source.clone())
            .selectable(live.is_some())
            .scrollable(false)
            .image_source(move |uri| {
                ImageSource::Image(
                    images
                        .get(uri.as_ref())
                        .cloned()
                        .unwrap_or_else(|| PLACEHOLDER.clone()),
                )
            });
        if let Some((manager, _)) = live {
            display.child(
                document
                    .link(|link, _| web_link(&link.url).then(|| link.clone()))
                    .on_link_click(move |url, _, _, c| {
                        if web_link(url) {
                            let _ = manager.update(c, |ui, _| ui.open_link(url));
                        }
                    }),
            )
        } else {
            // Keep link formatting. With no selectable text or link action,
            // the outgoing reader cannot take input or dispatch navigation.
            display.child(document.link(|_, _| None))
        }
    }
}

impl DocumentFrame {
    pub(in crate::manager) fn paint(&self, ui: &Manager) -> Option<Div> {
        self.0.borrow().as_ref().map(|face| face.view(ui, None))
    }
}

#[derive(IntoElement)]
pub(super) struct Reader {
    pub(super) manager: WeakEntity<Manager>,
    pub(super) source: String,
    pub(super) dark: bool,
    pub(super) frame: Option<DocumentFrame>,
}

impl RenderOnce for Reader {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let mut hash = DefaultHasher::new();
        (&self.source, self.dark).hash(&mut hash);
        let state = window.use_keyed_state(("figures", hash.finish()), cx, |_, c| {
            Figures::new(self.source.clone(), self.dark, c)
        });
        let Some(ui) = self.manager.upgrade() else {
            return div();
        };
        let ui = ui.read(cx);
        let figures = state.read(cx);
        let face = Face {
            source: if figures.body.is_empty() {
                self.source.into()
            } else {
                figures.body.clone().into()
            },
            images: figures.images.clone(),
            loading: figures.loading,
            failed: figures.failed,
            load: (!figures.remote.is_empty() && !ui.updates.locked && !ui.onboarding.playing)
                .then(|| {
                    (
                        format!("{} ({})", ui.tr("native.loadImages"), figures.remote.len()),
                        figures.origins(),
                    )
                }),
        };
        let view = face.view(ui, Some((self.manager, state.downgrade())));
        if let Some(frame) = self.frame {
            *frame.0.borrow_mut() = Some(face);
        }
        view
    }
}

#[cfg(test)]
mod tests {
    #[cfg(feature = "visual-check")]
    use super::{AppContext, Engine, STANDARD, TestAppContext, Value, json};
    use super::{Figures, diagram};

    #[test]
    fn markup_resolves_inline_and_reference_images_without_fetching_code_samples() {
        let source = concat!(
            "插图 ![Example](https://img.example.org/a.png)\r\n\r\n",
            "<img src='https://img.example.org/b.png' onerror='example' />\r\n\r\n",
            "![same][one] and ![alt][two]\n\n",
            "[one]: https://img.example.org/a.png\n[two]: https://img.example.org/c.png\n\n",
            "<img data-src='https://img.example.org/ignored' />\n\n",
            "![file](file:///secret)\n\n",
            "~~~html\n<img src='https://img.example.org/d.png'>\n~~~\n",
        );
        let doc = Figures::prepare(source.into(), false);
        assert!(doc.images.is_empty());
        assert_eq!(doc.remote.len(), 3);
        assert_eq!(doc.origins(), "img.example.org");
        assert_eq!(doc.remote[2], "https://img.example.org/c.png");
        assert!(doc.body.contains("![Example]"));
        assert!(doc.body.contains("![](<https://img.example.org/b.png>)"));
        assert!(doc.body.contains("~~~html"));
        assert!(!doc.body.contains("onerror"));
        assert!(!doc.loading);
    }

    #[test]
    fn diagrams_use_the_local_theme_and_unknown_syntax_keeps_the_original_code() {
        let input =
            "~~~Mermaid\nflowchart LR\n A[安装] --> B[启动]\n~~~\n\n~~~mermaid\nunknown: 42\n~~~";
        let light = Figures::prepare(input.into(), false);
        let dark = Figures::prepare(input.into(), true);
        let key = "oc2-figure://diagram/0";
        assert_eq!(light.images.len(), 1);
        assert!(dark.body.contains(key));
        assert!(light.body.contains("unknown: 42"));
        assert!(light.remote.is_empty());
        let image = &light.images[key];
        assert_ne!(image.bytes(), dark.images[key].bytes());
        assert!(image::load_from_memory(image.bytes()).unwrap().width() > 50);
        assert!(diagram(&"a".repeat(20_000), false).is_none());
    }

    #[cfg(feature = "visual-check")]
    #[gpui_kit::test]
    fn closing_the_document_stops_follow_up_requests(cx: &mut TestAppContext) {
        use crate::manager::interaction_tests::Desktop;
        let desktop = Desktop::new(cx);
        desktop.boot(cx);
        while desktop.requests.try_recv().is_ok() {}
        let mut state = None;
        desktop.update(cx, |ui, _, c| {
            let figures = c.new(|_| Figures::prepare(
                "![](https://img.example.org/a) ![](https://img.example.org/b) ![](https://img.example.org/c)".into(), false));
            assert!(desktop.requests.try_recv().is_err());
            figures.update(c, |figures, c| figures.next(ui, c));
            state = Some(figures);
        });
        desktop.answer(
            cx,
            "native_document_image",
            json!(STANDARD.encode(crate::ICON)),
        );
        desktop.update(cx, |_, _, c| {
            let figures = state.take().unwrap();
            assert_eq!(figures.read(c).images.len(), 1);
            assert!(figures.read(c).loading);
        });
        desktop.answer(cx, "native_document_image", Value::Null);
        assert!(desktop.requests.try_recv().is_err());
    }
}
