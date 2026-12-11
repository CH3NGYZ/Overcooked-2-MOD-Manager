//! Horde wave metadata and recipe lists are separate from levelInfo recipes.
use super::*;

impl Context {
    pub(crate) fn horde(&mut self, index: usize) -> Result<Option<Vec<HordePlayer>>, String> {
        let level_ref = *self.level_refs.get(index).ok_or_else(failure)?;
        let player_counts = self.levels[index].horde_players.clone();
        if player_counts.is_empty() {
            return Ok(None);
        }
        let mut players_data = Vec::new();
        for players in player_counts {
            let level = self.object(level_ref)?;
            let Some(config_value) = level.get(&format!("config_{players}p")) else {
                continue;
            };
            let Ok(config) = self.resolve(level_ref, config_value) else {
                continue;
            };
            let Ok(config_fields) = self.object(config) else {
                continue;
            };
            let Some(horde_value) = config_fields.get("hordeLevelConfig") else {
                continue;
            };
            let Ok(horde) = self.resolve(config, horde_value) else {
                continue;
            };
            let Ok(horde_fields) = self.object(horde) else {
                continue;
            };
            let mut waves = Vec::new();
            let wave_values = array(&horde_fields, "hordeWaveDataSOs");
            if wave_values.len() > 256 {
                return Err(failure());
            }
            for wave_value in wave_values {
                let wave = self.resolve(horde, wave_value)?;
                let wave_fields = self.object(wave)?;
                let enemy_values = array(&wave_fields, "enemies");
                let spawn_values = array(&wave_fields, "spawnTimes");
                if enemy_values.len() > 4096 || spawn_values.len() > 4096 {
                    return Err(failure());
                }
                let mut entries = Vec::new();
                for (position, enemy_value) in enemy_values.iter().enumerate() {
                    let name = match self.resolve(wave, enemy_value) {
                        Ok(enemy) => {
                            let fields = self.object(enemy)?;
                            let name = string_of(&fields, "prefabName");
                            let name = if name.is_empty() {
                                string_of(&fields, "m_Name")
                            } else {
                                name
                            };
                            name
                        }
                        Err(_) => "unresolved".into(),
                    };
                    let spawn_time = spawn_values.get(position).and_then(V::as_i32);
                    entries.push((name, spawn_time));
                }
                let enemies = group_enemies(entries);
                self.recipe_budget = 4096;
                self.menu_budget = 512;
                let mut recipes = Vec::new();
                if let Some(recipe_list) = wave_fields.get("recipeListSO") {
                    if let Ok(recipe_list) = self.resolve(wave, recipe_list) {
                        if let Ok(recipe_list_fields) = self.object(recipe_list) {
                            let recipe_entries = array(&recipe_list_fields, "recipes");
                            if recipe_entries.len() > 256 {
                                return Err(failure());
                            }
                            let mut icon_bytes = 0usize;
                            for entry in recipe_entries {
                                let mut recipe = self
                                    .resolve(recipe_list, entry)
                                    .and_then(|recipe| self.recipe(recipe, 0))
                                    .unwrap_or_else(|_| Recipe {
                                        name: String::new(),
                                        score: None,
                                        active: true,
                                        resolved: false,
                                        ingredients: vec![],
                                        icon: None,
                                        icon_source: String::new(),
                                        source: String::new(),
                                        error: Some(failure()),
                                        tiles: vec![],
                                    });
                                recipe.active = true;
                                icon_bytes += recipe.icon.as_ref().map_or(0, String::len);
                                if icon_bytes > 16 * 1024 * 1024 {
                                    recipe.icon = None;
                                    for tile in &mut recipe.tiles {
                                        for icon in
                                            tile.pictures.iter_mut().chain(&mut tile.modifiers)
                                        {
                                            icon.data_url = None;
                                        }
                                    }
                                }
                                for tile in &mut recipe.tiles {
                                    for icon in tile.pictures.iter_mut().chain(&mut tile.modifiers)
                                    {
                                        icon_bytes += icon.data_url.as_ref().map_or(0, String::len);
                                        if icon_bytes > 16 * 1024 * 1024 {
                                            icon.data_url = None;
                                        }
                                    }
                                }
                                recipes.push(recipe);
                            }
                        }
                    }
                }
                waves.push(HordeWave { enemies, recipes });
            }
            players_data.push(HordePlayer { players, waves });
        }
        Ok(Some(players_data))
    }
}

fn group_enemies(entries: impl IntoIterator<Item = (String, Option<i32>)>) -> Vec<HordeEnemy> {
    let mut grouped = BTreeMap::<String, BTreeMap<Option<i32>, usize>>::new();
    for (name, time) in entries {
        *grouped.entry(name).or_default().entry(time).or_default() += 1;
    }
    grouped
        .into_iter()
        .map(|(name, schedule)| HordeEnemy {
            count: schedule.values().sum(),
            spawn_times: schedule
                .into_iter()
                .map(|(time_seconds, count)| HordeSpawnTime {
                    time_seconds,
                    count,
                })
                .collect(),
            name,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;

    #[test]
    fn groups_enemy_counts_by_prefab_and_spawn_time() {
        let result = group_enemies([
            ("unbread_a".into(), Some(0)),
            ("unbread_a".into(), Some(0)),
            ("unbread_a".into(), Some(8)),
            ("unbread_c".into(), None),
        ]);
        assert_eq!(result.len(), 2);
        assert_eq!(result[0].name, "unbread_a");
        assert_eq!(result[0].count, 3);
        assert_eq!(result[0].spawn_times[0].time_seconds, Some(0));
        assert_eq!(result[0].spawn_times[0].count, 2);
        assert_eq!(result[0].spawn_times[1].time_seconds, Some(8));
        assert_eq!(result[1].spawn_times[0].time_seconds, None);
    }

    #[test]
    #[ignore = "requires the local XH Horde map and installed game resources"]
    fn real_xh_horde_reads_each_player_config_wave_and_recipe_list() {
        let game = Path::new("E:/SteamLibrary/steamapps/common/Overcooked! 2");
        let levels = game.join("BepInEx/plugins/oc2diylevel/levels");
        let set = std::fs::read_dir(levels)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .starts_with("xh_v1.2.5")
            })
            .unwrap();
        let info = std::fs::read_dir(&set)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.file_name()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .starts_with("info")
            })
            .unwrap();
        let mut context =
            Context::load_file(&info, &set, &crate::level_sets::paths::test_roots(game)).unwrap();
        let level = context
            .levels
            .iter()
            .position(|level| level.scene_name == "s_xh_horde_1")
            .expect("Horde level scene");
        assert_eq!(context.levels[level].horde_players, [1, 2, 3, 4]);
        let players = context.horde(level).unwrap().unwrap();
        assert_eq!(players.len(), 4);
        for config in players {
            assert_eq!(config.waves.len(), 4);
            assert_eq!(config.waves[0].enemies.len(), 3);
            assert_eq!(config.waves[0].recipes.len(), 16);
            assert_eq!(config.waves[3].recipes.len(), 49);
            let unbread_a = config.waves[0]
                .enemies
                .iter()
                .find(|enemy| enemy.name == "unbread_a")
                .unwrap();
            assert_eq!(unbread_a.count, 8);
            assert_eq!(unbread_a.spawn_times[0].time_seconds, Some(0));
            assert_eq!(unbread_a.spawn_times[1].time_seconds, Some(8));
            assert_eq!(
                config.waves[0]
                    .enemies
                    .iter()
                    .map(|enemy| enemy.name.as_str())
                    .collect::<std::collections::BTreeSet<_>>(),
                ["unbread_a", "unbread_b", "unbread_c"].into()
            );
        }
    }

    #[test]
    #[ignore = "requires the local muxixiao12 map set and game resources"]
    fn real_dongsanyue_late_menu_items_keep_their_icons() {
        let game = Path::new("E:/SteamLibrary/steamapps/common/Overcooked! 2");
        let levels = game.join("BepInEx/plugins/oc2diylevel/levels");
        let set = std::fs::read_dir(levels)
            .unwrap()
            .flatten()
            .map(|entry| entry.path())
            .find(|path| {
                path.is_dir()
                    && path
                        .file_name()
                        .unwrap_or_default()
                        .to_string_lossy()
                        .starts_with("muxixiao12_v2.25")
            })
            .expect("installed muxixiao12 map set");
        let info = set.join("info_muxixiao12");
        let mut context =
            Context::load_file(&info, &set, &crate::level_sets::paths::test_roots(game)).unwrap();
        let index = context
            .levels
            .iter()
            .position(|level| level.name_zh == "冬三月")
            .unwrap();
        let recipes = context.recipes(index).unwrap();
        assert!(recipes[141].icon.is_some(), "last dish icon was omitted");
        assert!(
            recipes[141]
                .tiles
                .iter()
                .flat_map(|tile| &tile.pictures)
                .any(|icon| icon.data_url.is_some()),
            "late menu ingredient icons were omitted"
        );
    }
}
