use super::*;
use gpui_kit::component::{
    color_picker::{ColorPickerEvent, ColorPickerState},
    input::{NumberInputEvent, StepAction},
    slider::{SliderEvent, SliderState},
};
mod view;

const PALETTE: [u32; 20] = [
    0xffa339, 0x5ba3dc, 0, 0xffffff, 0xff0000, 0xffcc00, 0x33cc33, 0x0066ff, 0x9933ff, 0xff66cc,
    0x666666, 0xcccccc, 0x990000, 0x996600, 0x999900, 0x006600, 0x006666, 0x000099, 0x660066,
    0xcc0066,
];

#[derive(Clone, Copy, Debug, Hash, PartialEq, Eq, Serialize, Deserialize)]
struct Style {
    color: u32,
    size: u8,
}

impl Default for Style {
    fn default() -> Self {
        Self { color: 0, size: 35 }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Draft {
    name: String,
    styles: Vec<Style>,
}

impl Draft {
    fn new(name: String) -> Self {
        Self {
            styles: vec![Style::default(); name.chars().count()],
            name,
        }
    }

    pub(super) fn from_legacy(value: &Value) -> Option<Self> {
        let name = value["name"].as_str()?;
        let colors = list(&value["colors"]);
        let sizes = list(&value["sizes"]);
        if colors.len() != sizes.len() || colors.len() != name.chars().count() || colors.len() > 119
        {
            return None;
        }
        let mut styles = Vec::with_capacity(colors.len());
        for (color, size) in colors.iter().zip(sizes) {
            let digits = text(color).strip_prefix('#')?;
            if digits.len() != 6 || !digits.bytes().all(|c| c.is_ascii_hexdigit()) {
                return None;
            }
            styles.push(Style {
                color: u32::from_str_radix(digits, 16).ok()?,
                size: u8::try_from(size.as_u64()?).ok()?,
            });
        }
        let draft = Self {
            name: name.into(),
            styles,
        };
        (draft.valid() && encode(&draft).encode_utf16().count() <= 119).then_some(draft)
    }

    fn valid(&self) -> bool {
        !self.name.trim().is_empty()
            && self.name.encode_utf16().count() <= 119
            && self.name.chars().count() == self.styles.len()
            && self
                .styles
                .iter()
                .all(|s| (1..=71).contains(&s.size) && s.color <= 0xffffff)
    }
}

#[derive(Clone, Copy, Hash, PartialEq, Eq)]
enum Tag {
    Color(u32),
    Size(u8),
}
impl Tag {
    fn open(self) -> String {
        match self {
            Self::Color(c) => format!("<color=#{c:06x}>"),
            Self::Size(n) => format!("<size={n}>"),
        }
    }
    fn close(self) -> &'static str {
        match self {
            Self::Color(_) => "</color>",
            Self::Size(_) => "</size>",
        }
    }
}

// Like the existing name encoder, consider both nesting orders. All states
// have emitted exactly the same Unicode characters, so the difference in
// length comes entirely from ASCII tags. Keep insertion order for ties.
fn encode(draft: &Draft) -> String {
    let mut units: Vec<(Style, String)> = vec![];
    for (ch, &style) in draft.name.chars().zip(&draft.styles) {
        if let Some((last, unit)) = units.last_mut()
            && *last == style
        {
            unit.push(ch)
        } else {
            units.push((style, ch.to_string()));
        }
    }
    let mut states: Vec<(Vec<Tag>, String)> = vec![(vec![], String::new())];
    for (target, unit) in units {
        let mut next: Vec<(Vec<Tag>, String)> = vec![];
        let mut index = HashMap::<Vec<Tag>, usize>::new();
        for (stack, prefix) in &states {
            let mut style = Style::default();
            for keep in 0..=stack.len() {
                if keep > 0 {
                    match stack[keep - 1] {
                        Tag::Color(c) => style.color = c,
                        Tag::Size(n) => style.size = n,
                    }
                }
                let mut opened = vec![];
                if target.color != style.color {
                    opened.push(Tag::Color(target.color));
                }
                if target.size != style.size {
                    opened.push(Tag::Size(target.size));
                }
                let mut base = prefix.clone();
                for tag in stack[keep..].iter().rev() {
                    base.push_str(tag.close());
                }
                for order in 0..if opened.len() == 2 { 2 } else { 1 } {
                    if order == 1 {
                        opened.reverse();
                    }
                    let mut tags = stack[..keep].to_vec();
                    tags.extend_from_slice(&opened);
                    let mut code = base.clone();
                    for tag in &opened {
                        code.push_str(&tag.open());
                    }
                    code.push_str(&unit);
                    if let Some(&i) = index.get(&tags) {
                        if code.len() < next[i].1.len() {
                            next[i].1 = code;
                        }
                    } else {
                        index.insert(tags.clone(), next.len());
                        next.push((tags, code));
                    }
                }
            }
        }
        if next.len() > 64 {
            next.sort_by_key(|(stack, s)| {
                s.len() + stack.iter().map(|tag| tag.close().len()).sum::<usize>()
            });
            next.truncate(64);
        }
        states = next;
    }
    states
        .into_iter()
        .map(|(stack, mut s)| {
            for tag in stack.into_iter().rev() {
                s.push_str(tag.close());
            }
            s
        })
        .min_by_key(String::len)
        .unwrap_or_default()
}

pub(super) struct Editor {
    input: Entity<InputState>,
    picker: Entity<ColorPickerState>,
    slider: Entity<SliderState>,
    delta: Entity<InputState>,
    draft: Option<Draft>,
    code: String,
    selection: Option<(usize, usize)>,
    dragging: bool,
    baseline: Option<Vec<u8>>,
    revision: u64,
}

fn color_code(color: Hsla) -> u32 {
    let rgba = color.to_rgb();
    let channel = |v: f32| (v * 255.).round() as u32;
    channel(rgba.r) << 16 | channel(rgba.g) << 8 | channel(rgba.b)
}

impl Editor {
    pub(super) fn new(w: &mut Window, c: &mut Cx) -> Self {
        let input = c.new(|c| InputState::new(w, c));
        let picker = c.new(|c| ColorPickerState::new(w, c).default_value(rgb(0)));
        let slider = c.new(|_| {
            SliderState::new()
                .min(-34.)
                .max(36.)
                .step(1.)
                .default_value(0.)
        });
        let delta = c.new(|c| InputState::new(w, c).default_value("0"));
        c.subscribe_in(&input, w, |ui, _, event: &InputEvent, w, c| {
            if matches!(event, InputEvent::PressEnter { .. }) && ui.name.draft.is_none() {
                ui.start_name(w, c);
            }
        })
        .detach();
        c.subscribe_in(&picker, w, |ui, _, event: &ColorPickerEvent, w, c| {
            let ColorPickerEvent::Change(color) = event;
            ui.set_name_color(color.map(color_code).unwrap_or_default(), w, c);
        })
        .detach();
        c.subscribe_in(&slider, w, |ui, _, event: &SliderEvent, w, c| match event {
            SliderEvent::Change(value) => ui.size_name(value.start() as i16, false, w, c),
            SliderEvent::Release(value) => ui.size_name(value.start() as i16, true, w, c),
        })
        .detach();
        c.subscribe_in(&delta, w, |ui, input, event: &InputEvent, w, c| {
            if matches!(event, InputEvent::PressEnter { .. } | InputEvent::Blur) {
                let step = input
                    .read(c)
                    .value()
                    .parse::<i16>()
                    .unwrap_or_default()
                    .clamp(-34, 36);
                if step != 0 {
                    ui.size_name(step, true, w, c);
                } else {
                    input.update(c, |state, c| state.set_value("0", w, c));
                }
            }
        })
        .detach();
        c.subscribe_in(&delta, w, |ui, _, event: &NumberInputEvent, w, c| {
            let step = match event {
                NumberInputEvent::Step(StepAction::Increment) => 1,
                NumberInputEvent::Step(StepAction::Decrement) => -1,
            };
            ui.size_name(step, true, w, c);
        })
        .detach();
        Self {
            input,
            picker,
            slider,
            delta,
            draft: None,
            code: String::new(),
            selection: None,
            dragging: false,
            baseline: None,
            revision: 0,
        }
    }

    pub(super) fn edit(&mut self, draft: Draft) {
        self.selection = None;
        self.dragging = false;
        self.baseline = None;
        self.code = encode(&draft);
        self.draft = Some(draft);
    }

    fn range(&self) -> Option<std::ops::RangeInclusive<usize>> {
        let (a, b) = self.selection?;
        Some(a.min(b)..=a.max(b))
    }

    fn selected_color(&self) -> u32 {
        self.range()
            .and_then(|range| self.draft.as_ref()?.styles.get(*range.start()))
            .map(|v| v.color)
            .unwrap_or_default()
    }

    fn sync_picker(&self, w: &mut Window, c: &mut Cx) {
        let color = self.selected_color();
        self.picker
            .update(c, |picker, c| picker.set_value(rgb(color), w, c));
    }

    fn reset_delta(&mut self, w: &mut Window, c: &mut Cx) {
        self.baseline = None;
        self.slider
            .update(c, |slider, c| slider.set_value(0., w, c));
        self.delta.update(c, |input, c| input.set_value("0", w, c));
    }

    pub(in crate::manager) fn select(
        &mut self,
        range: Option<(usize, usize)>,
        w: &mut Window,
        c: &mut Cx,
    ) {
        self.selection = range;
        self.sync_picker(w, c);
        self.reset_delta(w, c);
        c.notify();
    }
}

impl Manager {
    fn start_name(&mut self, w: &mut Window, c: &mut Cx) {
        let value = self.name.input.read(c).value().trim().to_string();
        if value.is_empty() {
            self.report("rename.pleaseEnterAName", true);
        } else if value.encode_utf16().count() > 119 {
            self.report("rename.exceedsThe238ByteLimit", true);
        } else {
            self.name.edit(Draft::new(value));
            self.name.select(None, w, c);
            self.status.clear();
        }
        c.notify();
    }

    fn set_name_color(&mut self, color: u32, w: &mut Window, c: &mut Cx) {
        self.style_name(|style| style.color = color);
        self.name.sync_picker(w, c);
        c.notify();
    }

    // Every preview in one drag uses the same baseline. A reversed drag
    // must undo its own preview, even if a character hit a size limit.
    fn size_name(&mut self, step: i16, finish: bool, w: &mut Window, c: &mut Cx) {
        if let Some(range) = self.name.range()
            && let Some(draft) = &mut self.name.draft
        {
            let before = self
                .name
                .baseline
                .get_or_insert_with(|| draft.styles.iter().map(|s| s.size).collect());
            for index in range {
                draft.styles[index].size = (before[index] as i16 + step).clamp(1, 71) as u8;
            }
            self.name.code = encode(draft);
            if !finish {
                self.name
                    .delta
                    .update(c, |input, c| input.set_value(step.to_string(), w, c));
            }
        } else if finish {
            self.report("rename.selectSomeTextFirst", true);
        }
        if finish {
            self.name.reset_delta(w, c);
        }
        c.notify();
    }

    fn style_name(&mut self, edit: impl Fn(&mut Style)) {
        let Some((a, b)) = self.name.selection else {
            self.report("rename.selectSomeTextFirst", true);
            return;
        };
        if let Some(draft) = self.name.draft.as_mut() {
            for s in &mut draft.styles[a.min(b)..=a.max(b)] {
                edit(s);
            }
            self.name.code = encode(draft);
        }
    }

    fn submit_name(&mut self, draft: Draft, push: bool) {
        if self.busy("copy_text") || self.busy("push_colorful_name") {
            return;
        }
        let code = encode(&draft);
        if !draft.valid() || code.encode_utf16().count() > 119 {
            self.report("rename.exceedsThe238ByteLimit", true);
            return;
        }
        let revision = self.name.revision;
        let (command, args) = if push {
            ("push_colorful_name", json!({"name":code}))
        } else {
            ("copy_text", json!({"text":code}))
        };
        self.call(command, args, move |ui, result, _, _| {
            if yes(&result["ok"]) {
                if revision == ui.name.revision {
                    ui.prefs.names.retain(|d| d != &draft);
                    ui.prefs.names.insert(0, draft);
                    ui.prefs.names.truncate(20);
                    ui.save_prefs();
                }
                ui.report(
                    if push {
                        "rename.pushed"
                    } else {
                        "common.action.copied"
                    },
                    false,
                );
            } else {
                ui.report(text(&result["message"]), true);
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::{Draft, encode};
    #[test]
    fn merges_runs_and_accounts_for_surrogate_pairs() {
        let mut draft = Draft::new("AB厨😀".into());
        assert_eq!(encode(&draft).encode_utf16().count(), 5);
        draft.styles[0].color = 0xff0000;
        draft.styles[1].color = 0xff0000;
        assert_eq!(encode(&draft), "<color=#ff0000>AB</color>厨😀");
        assert!(!Draft::new("😀".repeat(60)).valid());
        assert!(Draft::new("名".repeat(119)).valid());
    }
    #[test]
    fn nested_size_can_close_without_splitting_outer_color() {
        let mut draft = Draft::new("ABC".into());
        for style in &mut draft.styles {
            style.color = 0xff;
        }
        draft.styles[1].size = 50;
        assert_eq!(encode(&draft), "<color=#0000ff>A<size=50>B</size>C</color>");
    }
}

#[cfg(all(test, feature = "visual-check", debug_assertions))]
mod interaction {
    use super::{Draft, PALETTE, Page, color_code};
    use crate::manager::interaction_tests::Desktop;
    use gpui_kit::{TestAppContext, rgb};

    #[gpui_kit::test]
    fn drag_selects_characters_and_a_palette_click_never_reuses_a_cleared_selection(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| {
            ui.navigate(Page::Rename, w, c);
            ui.name.edit(Draft::new("Chef".into()));
        });
        desktop.drag_between(cx, "name-char-2", "name-char-0");
        desktop.click_at(cx, "name-color-ffa339", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.name.code, "<color=#ffa339>Che</color>f")
        });
        desktop.click_at(cx, "name-preview", 0.90, 0.50);
        desktop.click_at(cx, "name-color-ff0000", 0.5, 0.5);
        desktop.update(cx, |ui, _, _| {
            assert!(ui.name.selection.is_none());
            assert_eq!(ui.name.code, "<color=#ffa339>Che</color>f");
            assert!(ui.error);
        });
    }

    #[gpui_kit::test]
    fn size_gestures_use_the_original_selection_and_reset_without_rounding_colors(
        cx: &mut TestAppContext,
    ) {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| {
            ui.navigate(Page::Rename, w, c);
            let mut draft = Draft::new("AB😀".into());
            draft.styles[0].size = 64;
            ui.name.edit(draft);
            ui.name.select(Some((0, 1)), w, c);
            ui.size_name(17, false, w, c);
            assert_eq!(ui.name.draft.as_ref().unwrap().styles[0].size, 71);
            ui.size_name(-3, false, w, c);
            assert_eq!(ui.name.delta.read(c).value().as_str(), "-3");
            ui.size_name(-3, true, w, c);
            let draft = ui.name.draft.as_ref().unwrap();
            assert_eq!(
                draft.styles.iter().map(|s| s.size).collect::<Vec<_>>(),
                vec![61, 32, 35]
            );
            assert_eq!(ui.name.delta.read(c).value().as_str(), "0");
            assert!(ui.name.baseline.is_none());
            for color in PALETTE {
                assert_eq!(color_code(rgb(color).into()), color);
            }
            ui.name.picker.update(c, |picker, c| {
                picker.select_color(rgb(0x129abc).into(), w, c)
            });
        });
        desktop.update(cx, |ui, _, _| {
            let draft = ui.name.draft.as_ref().unwrap();
            assert_eq!(draft.styles[0].color, 0x129abc);
            assert_eq!(draft.styles[1].color, 0x129abc);
            assert_eq!(draft.styles[2].color, 0);
        });
        desktop.click_at(cx, "name-size-slider", 0.75, 0.5);
        desktop.update(cx, |ui, _, c| {
            assert!(ui.name.draft.as_ref().unwrap().styles[1].size > 32);
            assert_eq!(ui.name.slider.read(c).value().start(), 0.);
            assert!(ui.name.baseline.is_none());
        });
    }

    #[gpui_kit::test]
    fn clicking_a_history_row_restores_its_styles_without_submitting(cx: &mut TestAppContext) {
        let desktop = Desktop::new(cx);
        desktop.overview_fixture(cx);
        desktop.update(cx, |ui, w, c| {
            ui.navigate(Page::Rename, w, c);
            let mut draft = Draft::new("厨师".into());
            draft.styles[0].color = 0x235699;
            ui.prefs.names.push(draft);
        });
        while desktop.requests.try_recv().is_ok() {}
        desktop.click_at(cx, "name-history-entry", 0.04, 0.4);
        desktop.update(cx, |ui, _, _| {
            assert_eq!(ui.name.code, "<color=#235699>厨</color>师");
            assert!(ui.name.selection.is_none());
        });
        assert!(desktop.requests.try_recv().is_err());
    }
}
