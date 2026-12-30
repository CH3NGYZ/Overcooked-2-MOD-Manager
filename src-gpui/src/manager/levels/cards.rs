use super::*;

fn string(value: &Value) -> String {
    match value {
        Value::Number(n) => n.to_string(),
        Value::String(s) if !s.is_empty() => s.clone(),
        _ => "—".into(),
    }
}

fn names(values: &Value) -> String {
    list(values)
        .iter()
        .filter_map(Value::as_str)
        .collect::<Vec<_>>()
        .join(" · ")
}

// Menu tiles are a graph. Keep nested ingredients together and tolerate
// malformed back edges from third-party bundles.
fn ordered_tiles(tiles: &[Value]) -> Vec<usize> {
    let mut seen = vec![false; tiles.len()];
    let mut order = vec![];
    let mut stack = Vec::new();
    for root in 0..tiles.len() {
        stack.push(root);
        while let Some(index) = stack.pop() {
            if index >= tiles.len() || seen[index] {
                continue;
            }
            seen[index] = true;
            let tile = &tiles[index];
            order.push(index);
            stack.extend(
                list(&tile["children"])
                    .iter()
                    .rev()
                    .filter_map(|i| usize::try_from(i.as_u64()?).ok()),
            );
        }
    }
    order
}

impl Manager {
    pub(super) fn refresh_sheet(&mut self) {
        let Some(p) = self.preview.as_ref() else {
            return;
        };
        let level = p.current();
        let mut facts = vec![
            (self.tr("levelPreview.nameEnglish"), string(&level["name"])),
            (
                self.tr("levelPreview.nameChinese"),
                string(&level["name_zh"]),
            ),
            (self.tr("levelPreview.scene"), string(&level["scene_name"])),
            (
                self.tr("levelPreview.file"),
                self.tr(if yes(&level["scene_exists"]) {
                    "levelPreview.exists"
                } else {
                    "levelPreview.absent"
                }),
            ),
            (
                self.tr("levelPreview.minOrders"),
                string(&level["min_order_count"]),
            ),
            (
                self.tr("levelPreview.maxOrders"),
                string(&level["max_order_count"]),
            ),
        ];
        let recipes = if p.horde() {
            facts.push((
                self.tr("levelPreview.gameMode"),
                self.tr("levelPreview.hordeMode"),
            ));
            let players = &p.selected_player()["players"];
            if players.is_number() {
                facts.push((
                    self.tr("levelPreview.hordePlayers"),
                    format!(
                        "{} · {}",
                        self.tr(&format!("levelPreview.playerCount?count={players}")),
                        self.tr(&format!("levelPreview.hordeWave?number={}", p.wave + 1))
                    ),
                ));
            }
            for enemy in list(&p.selected_wave()["enemies"]) {
                let times = list(&enemy["spawn_times"])
                    .iter()
                    .map(|spawn| {
                        let count = &spawn["count"];
                        let seconds = &spawn["time_seconds"];
                        if seconds.is_null() {
                            format!("{} × {count}", self.tr("levelPreview.unresolved"))
                        } else {
                            self.tr(&format!(
                                "levelPreview.hordeSpawnAt?time={seconds}&count={count}"
                            ))
                        }
                    })
                    .collect::<Vec<_>>();
                let label = format!("{} × {}", string(&enemy["name"]), string(&enemy["count"]));
                facts.push((
                    label,
                    if times.is_empty() {
                        "—".into()
                    } else {
                        times.join(", ")
                    },
                ));
            }
            list(&p.selected_wave()["recipes"])
        } else {
            facts.push((
                self.tr("levelPreview.totalRecipes"),
                string(&level["recipe_count"]),
            ));
            facts.push((
                self.tr("levelPreview.activeRecipes"),
                string(&level["active_recipe_count"]),
            ));
            list(&p.detail["recipes"])
        };
        let sheet = Sheet {
            title: self.title(level),
            image: p.sheet.image.clone(),
            facts,
            recipes: recipes.iter().map(|row| self.preview_recipe(row)).collect(),
        };
        self.preview.as_mut().unwrap().sheet = sheet;
    }

    fn preview_recipe(&self, row: &Value) -> Recipe {
        let name = if text(&row["name"]).is_empty() {
            self.tr("levelPreview.unresolved")
        } else {
            string(&row["name"])
        };
        let status = self.tr(if yes(&row["active"]) {
            "levelPreview.active"
        } else {
            "levelPreview.inactive"
        });
        let score = string(&row["score"]);
        let summary = format!("{}  {score}   ·   {status}", self.tr("levelPreview.score"));
        let mut details = vec![];
        if !yes(&row["resolved"]) {
            details.push((
                self.tr("levelPreview.unresolved"),
                self.tr(text(&row["error"])),
            ));
        }
        let raw_tiles = list(&row["tiles"]);
        let mut tiles = vec![MenuTile::default(); raw_tiles.len()];
        let mut icons = vec![];
        let ingredients = names(&row["ingredients"]);
        if !ingredients.is_empty() {
            details.push((self.tr("levelPreview.ingredients"), ingredients));
        }
        for (key, label) in [
            ("source", "levelPreview.source"),
            ("icon_source", "levelPreview.mainImageSource"),
        ] {
            if !text(&row[key]).is_empty() {
                details.push((self.tr(label), string(&row[key])));
            }
        }
        let mut sources = std::collections::BTreeMap::<&str, Vec<&str>>::new();
        for index in ordered_tiles(raw_tiles) {
            let tile = &raw_tiles[index];
            let item = &mut tiles[index];
            item.children = list(&tile["children"])
                .iter()
                .filter_map(|i| usize::try_from(i.as_u64()?).ok())
                .filter(|i| *i < raw_tiles.len())
                .collect();
            let mut labels = vec![];
            for (key, slots) in [
                ("pictures", &mut item.pictures),
                ("modifiers", &mut item.modifiers),
            ] {
                for icon in list(&tile[key]) {
                    let label = text(&icon["name"]);
                    if !label.is_empty() {
                        labels.push(label);
                    }
                    let image = png(&icon["data_url"]);
                    icons.extend(image.iter().cloned());
                    slots.push(MenuIcon {
                        name: label.into(),
                        image,
                    });
                    let path = text(&icon["source"]);
                    if !path.is_empty() {
                        let group = sources.entry(path).or_default();
                        if !label.is_empty() && !group.contains(&label) {
                            group.push(label);
                        }
                    }
                }
            }
            if !labels.is_empty() {
                details.push((self.tr("levelPreview.steps"), labels.join(" → ")));
            }
        }
        if icons.is_empty() {
            icons.extend(png(&row["icon"]));
        }
        for (path, values) in sources {
            details.push((
                self.tr("levelPreview.imageSources"),
                format!("{path}\n{}", values.join(" · ")),
            ));
        }
        Recipe {
            name,
            summary,
            details,
            icons,
            tiles,
            score,
            active: yes(&row["active"]),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Preview, json, list, ordered_tiles};

    #[test]
    fn matches_all_names_and_orders_nested_tiles_without_loops() {
        let level = json!({"name":"Kitchen", "name_zh":"厨房", "scene_name":"Castle_01"});
        for term in ["kit", "厨房", "castle", ""] {
            assert!(Preview::matches(&level, term));
        }
        assert!(!Preview::matches(&level, "other"));
        let tiles = json!([{"children":[2,1,7]},{"children":[2]},{"children":[0]}]);
        let ordered = ordered_tiles(list(&tiles));
        assert_eq!(ordered.len(), 3);
        assert_eq!(ordered, [0, 2, 1]);
    }
}
