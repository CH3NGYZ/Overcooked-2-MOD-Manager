use super::*;

// A legacy profile is a best-effort import. Validate each setting separately
// so that one malformed name cannot discard a valid language or theme.
pub fn migrate_profile(input: Value) -> Option<Value> {
    let mut prefs = Preferences::default();
    let locale = text(&input["locale"]);
    if LABELS.contains_key(locale) {
        prefs.locale = locale.into();
    }
    let mode = text(&input["mode"]);
    if matches!(mode, "dark" | "light" | "auto") {
        prefs.mode = mode.into();
    }
    let accent = text(&input["accent"]);
    if controls::ACCENTS.iter().any(|(name, _)| *name == accent) {
        prefs.accent = accent.into();
    }
    if matches!(text(&input["publish_provider"]), "github" | "gitcode") {
        prefs.publish_provider = text(&input["publish_provider"]).into();
    }
    for (setting, raw) in prefs.sort_modes.iter_mut().zip(list(&input["sort_modes"])) {
        if matches!(text(raw), "name" | "time") {
            *setting = text(raw).into();
        }
    }
    for id in list(&input["read_announcements"])
        .iter()
        .filter_map(Value::as_str)
        .take(announcements::read_limit())
    {
        if !id.is_empty() && id.len() <= 512 && !prefs.read_announcements.iter().any(|s| s == id) {
            prefs.read_announcements.push(id.into());
        }
    }
    for name in list(&input["names"])
        .iter()
        .take(20)
        .filter_map(rename::Draft::from_legacy)
    {
        if !prefs.names.contains(&name) {
            prefs.names.push(name);
        }
    }
    if prefs.locale.is_empty()
        && prefs.mode.is_empty()
        && prefs.publish_provider.is_empty()
        && prefs.accent.is_empty()
        && prefs.sort_modes.iter().all(String::is_empty)
        && prefs.read_announcements.is_empty()
        && prefs.names.is_empty()
    {
        return None;
    }
    serde_json::to_value(prefs).ok()
}

#[cfg(test)]
mod tests {
    use super::{json, migrate_profile};
    #[test]
    fn import_preserves_unicode_styles_and_skips_invalid_or_sensitive_fields() {
        let valid = json!({"name":"汤🍲","colors":["#aa22FF","#000000"],"sizes":[35,40]});
        let result = migrate_profile(json!({"locale":"ja","mode":"dark","accent":"teal",
            "token":"ignored","publish_provider":"gitcode","sort_modes":["time","invalid"],
            "read_announcements":["a",null,"a","b"],"names":[
                valid,valid,{"name":"x","colors":["#bad"],"sizes":[30]},
                {"name":"x","colors":["#123456"],"sizes":[300]}]}))
        .unwrap();
        assert!(result.get("token").is_none());
        assert_eq!(result["locale"], "ja");
        assert_eq!(result["publish_provider"], "gitcode");
        assert!(migrate_profile(json!({"publish_provider":"unknown"})).is_none());
        assert_eq!(result["sort_modes"], json!(["time", ""]));
        assert_eq!(result["read_announcements"], json!(["a", "b"]));
        assert_eq!(result["names"].as_array().unwrap().len(), 1);
        assert_eq!(result["names"][0]["styles"][0]["color"], 0xaa22ff);
        assert_eq!(result["names"][0]["styles"][1]["size"], 40);
        assert!(migrate_profile(json!({"mode":"invalid","locale":null})).is_none());
    }
}
