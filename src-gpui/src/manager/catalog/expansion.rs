//! A package or map is a single outer card. Its members can be inspected
//! side by side. Changing the parent clears every expanded child.
use super::*;

#[derive(Default)]
pub(in crate::manager) struct Expansion {
    pub(in crate::manager) package: bool,
    pub(in crate::manager) members: std::collections::HashSet<String>,
    pub(in crate::manager) reveal: Option<String>,
    entrance: Option<(String, motion::BodyReveal)>,
}

impl Manager {
    pub(super) fn card_open(&self, key: &str, parent: Option<&str>) -> bool {
        match parent {
            Some(parent) => {
                self.expanded.as_deref() == Some(parent) && self.cards.members.contains(key)
            }
            None => self.expanded.as_deref() == Some(key),
        }
    }

    pub(super) fn toggle_card_from_header(
        &mut self,
        key: &str,
        parent: Option<&str>,
        package: bool,
        w: &mut Window,
        c: &mut Cx,
    ) {
        self.toggle_card(key, parent, package);
        self.cards.entrance = self
            .card_open(key, parent)
            .then(|| (key.into(), motion::BodyReveal::start(w, c)));
    }

    pub(super) fn card_body(
        &self,
        key: &str,
        body: impl IntoElement + Styled + 'static,
    ) -> AnyElement {
        if let Some((_, reveal)) = self
            .cards
            .entrance
            .as_ref()
            .filter(|(current, _)| current == key)
        {
            reveal.wrap(body).into_any_element()
        } else {
            body.into_any_element()
        }
    }

    fn toggle_card(&mut self, key: &str, parent: Option<&str>, package: bool) {
        if let Some(parent) = parent {
            if self.expanded.as_deref() != Some(parent) {
                self.expand_package(Some(parent.to_owned()));
                self.cards.package = self.page == Page::LocalMods;
            }
            if !self.cards.members.remove(key) {
                self.cards.members.insert(key.into());
            }
        } else if self.card_open(key, None) {
            self.expand_package(None);
        } else {
            self.expand_package(Some(key.into()));
            self.cards.package = package;
        }
        self.cards.reveal = Some(key.into());
    }

    pub(in crate::manager) fn click_outside_card(&mut self) {
        // The blank space around a package's members closes the inner cards.
        // Its own header is the only pointer target that collapses the shell.
        if self.cards.package {
            if self.cards.members.len() == 1 {
                self.cards.reveal = self.cards.members.iter().next().cloned();
            }
            self.cards.members.clear();
        } else {
            self.expand_package(None);
        }
    }

    pub(in crate::manager) fn show_local_item(&mut self, key: &str) {
        if self.page == Page::LocalMods {
            for package in local::packages(list(&self.data("get_local_mods")["mods"])) {
                if package.members.len() > 1
                    && package.members.iter().any(|item| row_key(item) == key)
                {
                    let parent = package.key.clone();
                    self.toggle_card(key, Some(&parent), false);
                    return;
                }
            }
        }
        self.expand_package(Some(key.into()));
        self.cards.reveal = Some(key.into());
    }

    /// Measure after sibling cards have closed. Only react to the actual user
    /// gesture, never to a repaint, metadata refresh or manual wheel scroll.
    pub(super) fn reveal_card(&self, card: Div, key: &str, expanded: bool) -> Div {
        if self.cards.reveal.as_deref() != Some(key) {
            return card;
        }
        let scroll = self.page_scroll.clone();
        card.on_children_prepainted(move |bounds, window, _| {
            let (Some(header), Some(end)) = (bounds.first(), bounds.last()) else {
                return;
            };
            let top = header.top();
            let bottom = end.bottom();
            let scroll = scroll.clone();
            window.on_next_frame(move |window, _| {
                let viewport = scroll.bounds();
                let margin = px(12.);
                let delta = if !expanded {
                    viewport.center().y - (top + bottom) / 2.
                } else if top < viewport.top() + margin
                    || bottom - top > viewport.size.height - margin * 2.
                {
                    viewport.top() + margin - top
                } else if bottom > viewport.bottom() - margin {
                    viewport.bottom() - margin - bottom
                } else {
                    return;
                };
                let mut offset = scroll.offset();
                offset.y = (offset.y + delta).clamp(-scroll.max_offset().y, px(0.));
                if offset != scroll.offset() {
                    scroll.set_offset(offset);
                    window.refresh();
                }
            });
        })
    }
}
