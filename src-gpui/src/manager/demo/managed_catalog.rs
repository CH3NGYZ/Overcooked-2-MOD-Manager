//! Installed catalogs with named groups, a catch-all and expandable children.
use super::*;

pub(in crate::manager) fn populate(ui: &mut Manager) {
    ui.data.insert(
        "get_local_mods",
        json!({"generation":1,"mods":[
            {"dll_file":"tools.dll","name":"厨房助手","enabled":true,"version":"1.2.0",
             "group_i18n":{"zh-CN":"厨房工具"},"package_id":"tools","package_name":"厨房工具包"},
            {"dll_file":"helper.dll","name":"联机助手","enabled":true,"version":"1.0",
             "group_i18n":{"zh-CN":"厨房工具"},"package_id":"tools","is_dependency":true},
            {"dll_file":"layout.dll","name":"料理布局","enabled":true,"version":"2.1",
             "group_i18n":{"zh-CN":"玩法调整"}},
            {"dll_file":"other.dll","name":"独立工具","enabled":false,"version":"1.0",
             "group_i18n":{"zh-CN":""}}
        ]}),
    );
    ui.data.insert(
        "get_level_sets",
        json!([
            {"dir_name":"winter","path":"demo/winter","name":"雪地厨房","group":"雪地地图",
             "enabled":true,"version":"1.2","level_count":2,"plugins":[
                {"file_name":"Snow.dll","path":"demo/winter/Snow.dll","name":"雪地工具","version":"1.0","enabled":true}
             ]},
            {"dir_name":"night","path":"demo/night","name":"星光餐厅","group":"夜景地图",
             "enabled":true,"version":"1.0","level_count":3},
            {"dir_name":"solo","path":"demo/solo","name":"独立地图","enabled":false,"level_count":1}
        ]),
    );
}
