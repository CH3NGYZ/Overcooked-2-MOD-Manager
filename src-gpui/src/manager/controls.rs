use super::*;

mod modal;
pub(super) use modal::ModalEcho;

pub(super) type ControlBounds = Rc<Cell<Bounds<Pixels>>>;

// Keep measuring the same control while its overlay is open. A window resize,
// a zoom change or an extra toolbar button can move it after the first click.
pub(super) fn measure_control(active: Option<&ControlBounds>) -> (Canvas<()>, ControlBounds) {
    let bounds = active.cloned().unwrap_or_default();
    let target = bounds.clone();
    let tracking = active.is_some();
    let measure = canvas(
        move |b, window, _| {
            if target.replace(b) != b && tracking {
                // Prepaint runs after the overlay has read the previous bounds.
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0();
    (measure, bounds)
}

#[derive(Clone, Copy)]
pub(super) struct Palette {
    pub body: u32,
    pub card: u32,
    pub rail: u32,
    pub tile: u32,
    pub line: u32,
    pub text: u32,
    pub muted: u32,
    pub accent: u32,
    pub danger: u32,
}

impl Palette {
    pub(super) fn tint(self, color: u32) -> Rgba {
        rgb(self.card).blend(rgba((color << 8) | 0x1a))
    }
}

// GPUI rasterizes an SVG mask only when its own style carries a color.
pub(super) fn glyph(name: &str, color: u32) -> Svg {
    let path = format!("icons/{name}.svg");
    #[cfg(feature = "visual-check")]
    {
        static ICONS: std::sync::LazyLock<std::collections::HashSet<String>> =
            std::sync::LazyLock::new(|| {
                gpui_kit::assets::AllAssets
                    .list("icons/")
                    .expect("enumerate bundled GPUI icons")
                    .into_iter()
                    .map(|name| name.to_string())
                    .collect()
            });
        assert!(ICONS.contains(&path), "missing UI icon {path}");
    }
    svg()
        .text_color(rgb(color))
        .path(path)
        .size_4()
        .flex_shrink_0()
}

pub(super) const ACCENTS: [(&str, u32); 9] = [
    ("slate", 0x64748b),
    ("gray", 0x6b7280),
    ("rose", 0xf43f5e),
    ("red", 0xef4444),
    ("orange", 0xf97316),
    ("amber", 0xf59e0b),
    ("green", 0x22c55e),
    ("teal", 0x14b8a6),
    ("blue", 0x3b82f6),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum DialogKind {
    Language,
    DeveloperSources(bool),
    SourceEditor {
        folder: bool,
        error: bool,
        testing: bool,
    },
    FrameworkGuide {
        crossover: bool,
        copied: bool,
    },
    Plain,
    Destructive,
    DownloadFailure,
    Markdown,
    ReleaseLoading(u64),
    ReleaseList,
    Release,
    RepositoryFile,
    Announcements,
    Benchmark,
    ChangeTransaction(u64),
    Config,
    DiscardConfig,
    PublishRepositories,
    InstallSource(bool),
}

pub(super) struct Dialog {
    pub kind: DialogKind,
    pub title: String,
    pub body: String,
    pub actions: Vec<(String, Handler)>,
    pub fields: Vec<(String, Entity<InputState>)>,
    pub editor: Option<Entity<TextareaState>>,
    pub pictures: Vec<(String, Arc<Image>)>,
}

impl Manager {
    // Keep text legible on white and dark surfaces independently of the
    // chosen swatch. Switch tracks and filled buttons use the swatch itself.
    pub(super) fn brand(&self) -> u32 {
        ACCENTS
            .iter()
            .find(|(name, _)| self.prefs.accent == *name)
            .map(|(_, color)| *color)
            .unwrap_or(0xf5aa35)
    }

    pub(super) fn positive(&self) -> u32 {
        if self.dark { 0x64d9af } else { 0x087857 }
    }

    pub(super) fn brand_text(&self) -> u32 {
        match self.prefs.accent.as_str() {
            "slate" | "gray" => 0xffffff,
            _ => 0x151619,
        }
    }

    pub(super) fn palette(&self) -> Palette {
        let accent = match (self.dark, self.prefs.accent.as_str()) {
            (true, "slate" | "gray") => 0xc2cbd8,
            (true, "rose" | "red") => 0xff8797,
            (true, "orange") => 0xff9b58,
            (true, "green") => 0x63db9a,
            (true, "teal") => 0x58d5c7,
            (true, "blue") => 0x82b6ff,
            (true, _) => 0xffb74c,
            (false, "slate" | "gray") => 0x485264,
            (false, "rose") => 0xbc2450,
            (false, "red") => 0xc5312f,
            (false, "orange") => 0xb6480a,
            (false, "green") => 0x147a49,
            (false, "teal") => 0x04766c,
            (false, "blue") => 0x255ec4,
            (false, _) => 0x9a570c,
        };
        if self.dark {
            Palette {
                body: 0x111316,
                rail: 0x181a1e,
                card: 0x1d2025,
                tile: 0x292c33,
                line: 0x31353e,
                text: 0xf2f3f6,
                muted: 0xa0a7b5,
                accent,
                danger: 0xff8290,
            }
        } else {
            Palette {
                body: 0xf5f6f8,
                rail: 0xffffff,
                card: 0xffffff,
                tile: 0xf1f3f6,
                line: 0xe1e4ea,
                text: 0x20232a,
                muted: 0x626b7d,
                accent,
                danger: 0xbf3141,
            }
        }
    }

    pub(super) fn apply_theme(&mut self, window: &mut Window, cx: &mut Cx) {
        self.menu_echo = None;
        self.dark = match self.prefs.mode.as_str() {
            "light" => false,
            "dark" => true,
            _ => matches!(
                window.appearance(),
                WindowAppearance::Dark | WindowAppearance::VibrantDark
            ),
        };
        Theme::change(
            if self.dark {
                ThemeMode::Dark
            } else {
                ThemeMode::Light
            },
            Some(window),
            cx,
        );
        let p = self.palette();
        let theme = Theme::global_mut(cx);
        theme.radius = px(8.);
        theme.radius_lg = px(12.);
        theme.colors.border = rgb(p.line).into();
        theme.colors.foreground = rgb(p.text).into();
        theme.colors.muted_foreground = rgb(p.muted).into();
        theme.colors.ring = rgb(p.accent).into();
        theme.colors.primary = rgb(self.brand()).into();
        theme.colors.background = rgb(p.card).into();
        cx.notify();
    }

    pub(super) fn row(&self) -> Div {
        div().flex().items_center().gap_2().flex_wrap()
    }

    pub(super) fn column(&self) -> Div {
        div().flex().flex_col().gap_3().min_w_0()
    }

    pub(super) fn card(&self) -> Div {
        let p = self.palette();
        self.column()
            .bg(rgb(p.card))
            .p_5()
            .border_1()
            .border_color(rgb(p.line))
            .rounded_xl()
            .when(!self.dark, |panel| panel.shadow_xs())
            .flex_shrink_0()
    }

    pub(super) fn sub(&self, label: &str) -> Div {
        div()
            .text_sm()
            .text_color(rgb(self.palette().muted))
            .child(self.tr(label))
    }

    pub(super) fn heading(&self, label: &str) -> Div {
        div()
            .font_weight(FontWeight::SEMIBOLD)
            .text_base()
            .child(self.tr(label))
    }

    // Bind the action to the painted surface. A child switch or menu owns its
    // click, so it can never also navigate or collapse the surrounding row.
    fn bind_click(
        &self,
        surface: Div,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let id = self.button_id.get();
        self.button_id.set(id + 1);
        surface
            .id(("action", id))
            .role(Role::Button)
            .cursor_pointer()
            .on_click(cx.listener(move |ui, _, window, cx| {
                cx.stop_propagation();
                action(ui, window, cx);
                cx.notify();
            }))
    }

    pub(super) fn interactive_row(
        &self,
        row: Div,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        self.bind_click(row, cx, action)
            .aria_label(self.tr(label))
            .hover(move |s| s.bg(p.tint(p.muted)))
            .active(move |s| s.bg(p.tint(p.accent)))
    }

    pub(super) fn clickable(
        &self,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        self.button_base(cx, action)
            .hover(move |s| s.bg(rgb(p.tile)))
    }

    pub(super) fn button_base(
        &self,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.bind_click(div(), cx, action)
            .flex()
            .items_center()
            .justify_center()
            .gap_1()
            .flex_shrink_0()
            .rounded_lg()
            .active(|style| style.opacity(0.78))
    }

    pub(super) fn badge(&self, label: &str, color: u32) -> Div {
        let p = self.palette();
        div()
            .flex()
            .items_center()
            .flex_shrink_0()
            .rounded_full()
            .px_2()
            .py(px(2.))
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(rgb(color))
            .bg(p.tint(color))
            .child(self.tr(label))
    }

    pub(super) fn empty_state(&self, icon: &str, title: &str, hint: &str) -> Div {
        let p = self.palette();
        self.card()
            .items_center()
            .justify_center()
            .py_10()
            .text_center()
            .gap_3()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .size_12()
                    .bg(rgb(p.tile))
                    .child(glyph(icon, p.muted).size_6()),
            )
            .child(self.heading(title))
            .when(!hint.is_empty(), |state| state.child(self.sub(hint)))
    }

    pub(super) fn section_title(&self, icon: &str, title: &str) -> Div {
        let p = self.palette();
        self.row()
            .flex_nowrap()
            .gap_2()
            .child(glyph(icon, p.accent).size_5())
            .child(self.heading(title))
    }

    pub(super) fn section(&self, icon: &str, title: &str) -> Div {
        let p = self.palette();
        self.card().p_0().gap_0().overflow_hidden().child(
            self.section_title(icon, title)
                .px_4()
                .py_3()
                .border_b_1()
                .border_color(rgb(p.line)),
        )
    }

    pub(super) fn entry_row(
        &self,
        icon: &str,
        title: &'static str,
        description: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        let destructive = icon == "trash";
        let color = if destructive { p.danger } else { p.muted };
        let caption = self
            .column()
            .flex_1()
            .gap_1()
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(rgb(if destructive { color } else { p.text }))
                    .child(self.tr(title)),
            )
            .when(!description.is_empty(), |text| {
                text.child(self.sub(description).text_xs())
            });
        let row = self
            .row()
            .w_full()
            .flex_nowrap()
            .gap_3()
            .min_h_12()
            .px_4()
            .py_3()
            .flex_shrink_0()
            .child(glyph(icon, color).size_5())
            .child(caption)
            .child(glyph("chevron-right", p.muted));
        self.interactive_row(row, title, cx, action)
            .debug_selector(|| title.into())
    }

    pub(super) fn button(
        &self,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        self.action_button("", label, cx, action)
    }

    pub(super) fn action_button(
        &self,
        image: &str,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        self.labeled_button(image, p.text, label, cx, action)
            .bg(rgb(p.tile))
            .border_color(rgb(p.line))
            .hover(move |s| {
                s.bg(p.tint(p.muted))
                    .border_color(rgba((p.muted << 8) | 0x66))
            })
    }

    fn labeled_button(
        &self,
        image: &str,
        color: u32,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let label = self.tr(label);
        self.button_base(cx, action)
            .aria_label(label.clone())
            .min_h_8()
            .px_3()
            .py_1()
            .gap_2()
            .border_1()
            .text_sm()
            .font_weight(FontWeight::MEDIUM)
            .when(!image.is_empty(), |el| el.child(glyph(image, color)))
            .child(label)
    }

    pub(super) fn danger_button(
        &self,
        icon: &str,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let p = self.palette();
        self.labeled_button(icon, p.danger, label, cx, action)
            .text_color(rgb(p.danger))
            .bg(p.tint(p.danger))
            .border_color(p.tint(p.danger))
            .hover(move |s| s.border_color(rgb(p.danger)))
    }

    pub(super) fn primary_button(
        &self,
        image: &str,
        label: &str,
        cx: &Cx,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) -> Stateful<Div> {
        let brand = self.brand();
        self.labeled_button(image, self.brand_text(), label, cx, action)
            .bg(rgb(brand))
            .text_color(rgb(self.brand_text()))
            .border_color(rgb(brand))
            .font_weight(FontWeight::SEMIBOLD)
            .hover(move |s| {
                s.bg(rgb(brand).blend(rgba(0xffffff26)))
                    .border_color(rgb(brand))
            })
    }

    pub(super) fn go(&self, label: &str, page: Page, cx: &Cx) -> Stateful<Div> {
        self.button(label, cx, move |ui, w, c| ui.navigate(page, w, c))
    }

    pub(super) fn run_button(
        &self,
        label: &str,
        command: &'static str,
        args: Value,
        cx: &Cx,
    ) -> Stateful<Div> {
        self.button(label, cx, move |ui, _, _| ui.perform(command, args.clone()))
    }

    pub(super) fn ask(
        &mut self,
        title: &str,
        body: &str,
        action: impl Fn(&mut Self, &mut Window, &mut Cx) + 'static,
    ) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr(title),
            body: self.tr(body),
            actions: vec![(self.tr("common.action.ok"), Rc::new(action))],
            fields: vec![],
            editor: None,
            pictures: vec![],
        });
    }

    pub(super) fn confirm_delete(
        &self,
        label: &'static str,
        body: String,
        command: &'static str,
        args: Value,
        cx: &Cx,
    ) -> Stateful<Div> {
        self.danger_button("trash", label, cx, move |ui, _, _| {
            let args = args.clone();
            ui.ask(label, &body, move |ui, _, _| {
                ui.perform(command, args.clone())
            });
            ui.dialog.as_mut().unwrap().kind = DialogKind::Destructive;
        })
    }

    pub(super) fn confirm_button(
        &self,
        label: &'static str,
        body: String,
        command: &'static str,
        args: Value,
        cx: &Cx,
    ) -> Stateful<Div> {
        self.button(label, cx, move |ui, _, _| {
            let args = args.clone();
            ui.ask(label, &body, move |ui, _, _| {
                ui.perform(command, args.clone())
            });
        })
    }

    pub(super) fn choices(&mut self, title: &str, choices: Vec<(String, Handler)>) {
        self.dialog = Some(Dialog {
            kind: DialogKind::Plain,
            title: self.tr(title),
            body: String::new(),
            actions: choices,
            fields: vec![],
            editor: None,
            pictures: vec![],
        });
    }
}
