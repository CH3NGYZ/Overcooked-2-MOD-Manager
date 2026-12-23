//! 读取一个 OC2 地图集 `info` 文件的元数据，拼出可直接贴进 Release note 的
//! `<!-- oc2-map -->` 声明块。
//!
//! ## 为什么单独做一个 exe
//!
//! 地图作者与 CI 只需要「这个 info 是谁的、叫什么、什么版本」，不需要整个管理器。
//! 管理器是 Tauri 应用（几十 MB + 系统依赖），塞进别人的 GitHub Action 太重。
//!
//! ## 为什么用 `#[path]` 复用应用里的解析器，而不是复制一份
//!
//! `info` 是 UnityFS AssetBundle，解析逻辑 680 行，踩过的坑有：LZMA 数据块
//! （`unityfs` 只有 LZ4 分支）、字段对齐、把截图纹理当元数据对象逐字节展开
//! 导致扫描卡死。复制一份等于把这套坑再踩一遍，而且两份实现一定会漂移。
//!
//! 于是把应用的这些共享模块**原样**编进本 crate：
//!
//! - `src-tauri/src/asset_bundle.rs` —— 解析本体；
//! - `src-tauri/src/locale_tag.rs` —— `ParseError::Display` 需要的 tag 编码
//!   （百分号编码的字符白名单只有一份实现，不在工具里另写一套）；
//! - `src-tauri/src/version_range.rs` —— 关系区间解析与规范化，保证工具生成的
//!   写法能被管理器读取。
//!
//! 代价是**单向耦合**：应用侧改这些文件时，如果新增了别的 `crate::` 依赖，
//! 本 crate 会直接编译失败（响亮地坏，而不是静默不一致）。改完记得跑一次
//! `cargo build --manifest-path tools/oc2-info/Cargo.toml`。
//!
//! ## 为什么分成「info 读四个字段 + 命令行走其余」
//!
//! 声明块里的字段只有四类来源：
//!
//! 1. **身份**（`level_set_name` / `level_set_name_zh` / `author`）—— 只能从
//!    info 里读，人抄一遍就会抄错，而抄错的表现是「装完认不出本地关卡集」；
//! 2. **展示名与分组名**（`name_i18n.*` / `group_i18n.*`）—— 展示名默认取
//!    info 里的中英名，分组名默认取作者名（同一作者的多张图在管理器里收进
//!    同一组），作者想改才用参数覆盖；
//! 3. **asset / mapid / 关系** 由作者明确指定。
//! 4. **asset_versions** 由作者按发布顺序逐项给出包版本和 info 版本，末项最新。
//!
//! 命令行为主、环境变量为辅：人手动跑一张图时命令行更直接；CI 里环境变量
//! 更好放（`env:` 段一次配好，命令只变 `--info`）。两者同名项以命令行为准。
//!
//! ## 关系为什么有三种而不是一种
//!
//! 与应用侧 `models::RelationKind` 逐字对齐 —— 依赖、兼容、冲突本质上是同一个
//! 问题（「对某个 GUID 的版本区间有什么要求」），只是满足与违反时的含义不同：
//!
//! - `requires`   目标**必须存在**且版本落在区间内；缺失或版本不符 → 缺依赖。
//! - `compatible` 目标**若存在**，版本必须落在区间内；否则不兼容、要卸载。
//! - `conflicts`  目标**若存在**且版本落在区间内 → 冲突、要卸载。
//!
//! 声明块用 `relations` 数组，每行通过 `kind` 与 `guid` / `mapid` / `filename` 表明关系。

#[allow(dead_code)] // 共享模块也包含管理器专用的诊断入口。
#[path = "../../../src-tauri/src/locale_tag.rs"]
mod locale_tag;

#[allow(dead_code)] // 工具复用解析与转换，内容去重入口由管理器使用。
#[path = "../../../src-tauri/src/asset_bundle.rs"]
mod asset_bundle;

/*
 * `version_range.rs` 是版本区间的唯一实现（应用侧解析关系时也用它）。
 * 这里同样 `#[path]` 原样编进来，保证「工具放行的写法，管理器一定读得懂」——
 * 工具里另写一套，两份规则迟早漂移成「生成时没报错、解析时才炸」。
 */
#[allow(dead_code)] // 工具只用到 parse / canonical / clauses，其余是应用侧入口
#[path = "../../../src-tauri/src/version_range.rs"]
mod version_range;

#[path = "../../../src-tauri/src/map_level_names.rs"]
mod map_level_names;

/*
 * `asset_bundle.rs` 里写的是 `xz2::stream::...`，那是它原来用的 crates.io 依赖。
 * 默认转换版使用原生 xz2/liblzma，与共享转换器使用同一解码实现；
 * --no-default-features 的只读版将本 crate 登记为外部 crate `xz2`，
 * 通过 src/xz2.rs 的纯 Rust 兼容层复用解析代码，避免 C 工具链。
 */
#[cfg(feature = "bundle-recompression")]
extern crate native_xz2 as xz2;
#[cfg(not(feature = "bundle-recompression"))]
extern crate self as xz2;

#[cfg(not(feature = "bundle-recompression"))]
#[path = "xz2.rs"]
mod xz2_compat;
// `xz2::stream` 直接落到这个再导出上
#[cfg(not(feature = "bundle-recompression"))]
pub use xz2_compat::stream;
mod convert;

use std::collections::BTreeMap;
use std::process::ExitCode;

#[path = "../../../src-tauri/src/relation_groups.rs"]
mod relation_groups;
#[path = "../../../src-tauri/src/relation_tables.rs"]
mod relation_tables;

use asset_bundle::{LevelSetMetadata, ParseError};
use version_range::{VersionRange, fold_bounds};

/// 用法说明。`--help` 与参数错误共用，避免两处文案漂移。
///
/// 每个参数都写清「是什么、写什么、不给会怎样」：这份文本既是 `--help`，
/// 也是作者唯一需要读的说明（README 是它的加长版）。
const USAGE: &str = r#"oc2-info —— 读取 OC2 地图集 info，生成 Release note 的 oc2-map 声明块

用法：
  oc2-info --info <info 文件路径> [选项]   读 info 生成声明块
  oc2-info --print <note 文件>             回读已有声明块，校验后重新输出
  oc2-info --convert2lz4hc3 <文件或文件夹>  LZMA → LZ4HC3
  oc2-info --convert2lzma <文件或文件夹>    LZ4 / LZ4HC → LZMA

读取 info 时必填（转换和 --print 模式不需要）：
  --info <路径>        本地 info 文件路径（ZIP 里 BepInEx/plugins/OC2DIYLevel/levels/<集>/info）

展示名（不写就用 info 里的中英名）：
  --zh <名字>          简中展示名
  --zh-tw <名字>       繁中展示名
  --en <名字>          英文展示名
  --ko <名字>          韩文展示名
  --ja <名字>          日文展示名

分组名（管理器按它给地图分桶；不给就把中英都写成作者名）：
  --group-zh <名字>    简中分组名
  --group-zh-tw <名字> 繁中分组名
  --group-en <名字>    英文分组名
  --group-ko <名字>    韩文分组名
  --group-ja <名字>    日文分组名
  默认只有中英两种语言（同取作者名），其余语言不写、交给前端回退链；
  显式给了哪个语言就只覆盖哪个语言。

卡片说明（地图下载页卡片上的一两句话，可选）：
  --note <文字>        单语言说明（写进 note，作为各语言的兜底）
  --note-zh <文字>     简中说明
  --note-zh-tw <文字>  繁中说明
  --note-en <文字>     英文说明
  --note-ko <文字>     韩文说明
  --note-ja <文字>     日文说明
  --note-file-zh <路径>     从文件原样读取简中说明
  --note-file-zh-tw <路径>  从文件原样读取繁中说明
  --note-file-en <路径>     从文件原样读取英文说明
  --note-file-ko <路径>     从文件原样读取韩文说明
  --note-file-ja <路径>     从文件原样读取日文说明
  --note-file-de <路径>     从文件原样读取德文说明
  --note-file-fr <路径>     从文件原样读取法文说明
  --note-file-it <路径>     从文件原样读取意大利文说明
  --note-file-es-es <路径>  从文件原样读取西班牙文说明
  --note-file-ru <路径>     从文件原样读取俄文说明
  --note-file-pl <路径>     从文件原样读取波兰文说明
  --note-file-pt-br <路径>  从文件原样读取巴西葡萄牙文说明
  不给就不写，管理器在卡片上显示「此地图暂无说明」。

发布信息（info 里没有，必须由作者给）：
  --asset <模板>       资产名模板，必须含 ${version} 占位符
                       例：--asset "daxue_v${version}.zip"
                       不给则不写 asset 行（管理器退回源文档条目的 asset_rules）
  --latest <地图包版本>  写入 latest_mapset_version，省略时不猜测包版本。
                       latest_info_version 自动取自当前 info。管理器忽略这两个说明字段。
  --asset-version <地图包版本> <info版本>   向 asset_versions 追加一项，可重复
                       例：--asset-version 0.3.1 0.3.1 --asset-version 0.3.2 0.3.1
                       按输入顺序从旧到新，末项最新。未指定则不生成版本表。

关系参数必须明确写目标参数，可重复。地图 ID 和版本区间务必加引号。
  --mapid <本地图 ID>                         在声明块中登记本地图的显式稳定 ID
  --relations-for <本地图版本区间>             开始一组按本地图版本选择的关系覆盖
  --requires   --guid <GUID> [--version <区间>] 必须存在且版本符合要求
  --group <组名>                               将当前 requires + guid 加入依赖组，组内任一项满足即可
  --install-by-default                        当前依赖组成员是首选安装项；必须同时给 --group
  --optional                                  当前 requires 为可选；同组成员须全部给或全部省略
  --compatible --guid <GUID> [--version <区间>] 已安装时版本必须符合要求
  --conflicts  --guid <GUID> [--version <区间>] [--location <目录>] 已安装且命中时冲突
  --requires   --mapid <地图 ID> [--version <区间>] 必须安装指定地图
  --compatible --mapid <地图 ID> [--version <区间>] 地图已安装时版本必须符合要求
  --conflicts  --mapid <地图 ID> [--version <区间>] [--location <目录>] 与指定地图冲突
  --requires   --filename <文件名> [--location <目录>] [--hash <SHA-256>] 依赖指定文件
  --conflicts  --filename <文件名> [--location <目录>] [--hash <SHA-256>] 与指定文件冲突

  先用目标数据源明确声明的 mapid，不从作者、地图名或 uid 推导。
  --conflicts --mapid "example.maps.breakfast" --version ">=0.3.0,<0.4.0"
  --conflicts --guid com.example.oldloader --location "BepInEx/plugins/Legacy"
  --conflicts --filename common-old --location "BepInEx/plugins/Legacy"

  --relations-for 选择本地图包版本，关系上的 --version 选择目标版本。端点按比较符处理。
  --relations-for "<=1.9.9" 后的规则属于该版本组；未命中任何版本组时使用 default。
  命中 by_version 后整组替换 default，不合并。没有 --location 表示不限制目录，
  文件目标省略 --location 时检查 BepInEx/plugins 本层。目录只匹配直接父目录。
  每条关系写入 [[relations.default.rules]] 或 [[relations.by_version.rules]]。
  本地图的 --mapid 必须放在所有关系之前，省略时不推导。

  区间写法（version 表达式，逗号 = 同时满足，参数务必加引号）：
    >=1.0          只有下限（含）        >1.0    只有下限（不含）
    <=2.0          只有上限（含）        <2.0    只有上限（不含）
    >=1.0,<2.0     上下限都要（推荐）
    ==1.2.3        精确等于（=1.2.3 也接受）
    !=1.2.3        排除这个版本
    *              不限制版本（conflicts 里表示「只要装了就不行」）
  不支持 `~=`：兼容某一段请写成明确的上下限，例如 >=1.0,<2.0

  同一依赖组的 GUID 不可重复（忽略大小写），最多一个 --install-by-default。
  --relations-for 后使用相同的依赖组参数；不同版本覆盖独立校验。
  prerelease 通过 OC2_MAP_RELATIONS 的 JSON 写法设置，见 README「关系」一节。

其它：
  --convert2lz4hc3     把 LZMA Bundle 转为 LZ4HC3；原 --convert 已改名
  --convert2lzma       把 LZ4 或任意等级的 LZ4HC Bundle 转为 LZMA
                       两个参数互斥，后接一个文件或文件夹路径，忽略其他操作和环境变量；
                       文件夹递归按内容识别 UnityFS，不跟随链接或直接处理 ZIP；
                       转换校验后替换原文件。跳过无需转换的 Bundle 和普通文件。
                       不输出 JSON / 声明块，汇总写 stderr，失败退出 1
  --json               输出地图身份、关卡、路径与外部引用，仅显式指定时含 mapid
  --print <note 文件>  校验并输出 <!-- oc2-map --> 块，保留版本表顺序及关系覆盖组，
                       版本表使用 asset_versions，关系只接受 relations.default / relations.by_version。
                       只读文件、不修改。与 --info / --json 互斥
  --help, -h           显示这段说明

环境变量（CI 用；与命令行同名项时以命令行为准）：
  OC2_MAP_NAME_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA   展示名
  OC2_MAP_GROUP_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA  分组名（缺省 = 作者名）
  OC2_MAP_NOTE / OC2_MAP_NOTE_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA
     卡片说明（单语言与五语，可选）
  OC2_MAP_ASSET                                        资产名模板（含 ${version}）
  OC2_MAP_LATEST_VERSION                               可选的地图包版本说明（--latest 优先）
  OC2_MAP_REQUIRES / OC2_MAP_COMPATIBLE / OC2_MAP_CONFLICTS
      JSON 对象，例如 {"dev.gua.overcooked.diylevel":">=0.10.0,<0.12.0"}
      对象值支持 version / prerelease / optional / location。旧 min_version 和 max_version 折成 version。
      OC2_MAP_CONFLICTS 也接受 {"common-old":{"filepath":"BepInEx/plugins/Legacy/common-old"}}。
  OC2_MAP_RELATIONS
      默认关系 JSON 数组，每项填写 kind，并从 guid、mapid、filename 中选择一个目标字段。
      requires + guid 可加 group 和可选布尔字段 install_by_default。
      例：[{"kind":"requires","mapid":"community.daxue","version":">=0.3.1"},
           {"kind":"conflicts","filename":"old.dll","location":["BepInEx/plugins/Legacy"]}]
      GUID 与地图 ID 可省略 version。目录范围用于 conflicts 和 requires + filename。
      location 可写单个目录或目录数组，只匹配直接父目录。filename 支持 DLL 等精确文件名，
      只用于 requires / conflicts，不接受版本和预发布条件。可选目录限 BepInEx/plugins
      及其子目录（地图目录除外），省略时只检查 BepInEx/plugins 的直接文件。
      filename 可加 hash（64 位十六进制 SHA-256），只匹配指定目录内内容相同的同名文件。
      地图 ID 使用 mapid 字段，保留原本的大小写。
Windows 下可直接用同目录的 oc2-info.bat：它会定位 exe、切到 UTF-8 代码页
并原样转发参数，参数与本说明完全一致。

退出码：0 成功；1 读取、解析或参数内容有误；2 参数形式错误。
"#;

/// 展示名：环境变量名 ↔ `name_i18n` 的语言键。
///
/// 数组顺序就是输出顺序（与内置源文件里 `name_i18n` 的书写顺序一致），
/// 不排序：作者读块时按固定顺序扫一遍，比字母序好认。
const NAME_ENV_KEYS: [(&str, &str); 5] = [
    ("OC2_MAP_NAME_I18N_ZH_CN", "zh-CN"),
    ("OC2_MAP_NAME_I18N_ZH_TW", "zh-TW"),
    ("OC2_MAP_NAME_I18N_EN", "en"),
    ("OC2_MAP_NAME_I18N_KO", "ko"),
    ("OC2_MAP_NAME_I18N_JA", "ja"),
];

/// 卡片说明：环境变量名 ↔ `note_i18n` 的语言键（顺序同 `NAME_ENV_KEYS`）。
///
/// 说明是**短句**（「共 2 张关卡」这种），与卡片下方的长文无关 —— 长文是
/// Release note 块外面的正文，不经过这个工具。
const NOTE_ENV_KEYS: [(&str, &str); 5] = [
    ("OC2_MAP_NOTE_I18N_ZH_CN", "zh-CN"),
    ("OC2_MAP_NOTE_I18N_ZH_TW", "zh-TW"),
    ("OC2_MAP_NOTE_I18N_EN", "en"),
    ("OC2_MAP_NOTE_I18N_KO", "ko"),
    ("OC2_MAP_NOTE_I18N_JA", "ja"),
];

/// 文件参数与语言键，前五项沿用原有说明的输出顺序。
const NOTE_FILE_ARGS: [(&str, &str); 12] = [
    ("--note-file-zh", "zh-CN"),
    ("--note-file-zh-tw", "zh-TW"),
    ("--note-file-en", "en"),
    ("--note-file-ko", "ko"),
    ("--note-file-ja", "ja"),
    ("--note-file-de", "de"),
    ("--note-file-fr", "fr"),
    ("--note-file-it", "it"),
    ("--note-file-es-es", "es-ES"),
    ("--note-file-ru", "ru"),
    ("--note-file-pl", "pl"),
    ("--note-file-pt-br", "pt-BR"),
];

/// 分组名：环境变量名 ↔ `group_i18n` 的语言键。
///
/// 管理器按它给地图分桶（`map_sources/release_tags.rs::note_block_map` 在块里
/// 没写分组时先用作者，作者为空才用显示名）。默认值只写 zh-CN 与 en、都取作者
/// 名：作者名通常是个不需要翻译的 ID，硬翻成韩/日只会更糟。
const GROUP_ENV_KEYS: [(&str, &str); 5] = [
    ("OC2_MAP_GROUP_I18N_ZH_CN", "zh-CN"),
    ("OC2_MAP_GROUP_I18N_ZH_TW", "zh-TW"),
    ("OC2_MAP_GROUP_I18N_EN", "en"),
    ("OC2_MAP_GROUP_I18N_KO", "ko"),
    ("OC2_MAP_GROUP_I18N_JA", "ja"),
];

const RELATIONS_ENV: &str = "OC2_MAP_RELATIONS";

/// 关系种类。与应用侧 `models::RelationKind` 一一对应，键名就是 `kind` 的取值。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
enum RelationKind {
    Requires,
    Compatible,
    Conflicts,
}

impl RelationKind {
    /// 输出顺序 = 从「必须存在」到「不许共存」的语义顺序。
    const ALL: [Self; 3] = [Self::Requires, Self::Compatible, Self::Conflicts];

    /// `kind` 字段值，同时也是命令行开关名与 `OC2_MAP_*` 环境变量名的词根。
    fn key(self) -> &'static str {
        match self {
            Self::Requires => "requires",
            Self::Compatible => "compatible",
            Self::Conflicts => "conflicts",
        }
    }

    fn env_key(self) -> &'static str {
        match self {
            Self::Requires => "OC2_MAP_REQUIRES",
            Self::Compatible => "OC2_MAP_COMPATIBLE",
            Self::Conflicts => "OC2_MAP_CONFLICTS",
        }
    }

    /// 只有依赖能标 `optional`：「可选的冲突」「可选的兼容」自相矛盾，
    /// 应用侧 `validate_repository` 也按同一条规则拒绝。
    fn allows_optional(self) -> bool {
        matches!(self, Self::Requires)
    }
}

/// CLI 和 CI 按名提供的关系值。渲染时转换为统一条目。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RelationValue {
    /// version 表达式原文：`>=1.0` / `<=2.0` / `>=1.0,<2.0` / `==1.2.3` / `*`。
    Range(String),
    /// 带高级字段的写法；命令行表达不了，只能从环境变量 JSON 或回读块来。
    Detailed(RelationDetails),
    /// 普通文件路径冲突，来自 OC2_MAP_CONFLICTS 或 file_conflicts。
    FileConflict {
        filepath: String,
        hash: Option<String>,
    },
}

/// `version` 为空表示不限版本。仅 CI JSON 接受分开的上下限，读取时合并为 version。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RelationDetails {
    version: String,
    prerelease: Option<bool>,
    location: Option<Vec<String>>,
    optional: bool,
    group: Option<String>,
    install_by_default: Option<bool>,
}

/// 输出时合并按名索引的 CLI / CI 声明和逐条提供的规则。
#[derive(Debug, Default)]
struct Relations {
    requires: BTreeMap<String, RelationValue>,
    compatible: BTreeMap<String, RelationValue>,
    conflicts: BTreeMap<String, RelationValue>,
    rows: Vec<relations_wire::RelationRow>,
    file_conflicts: Vec<relations_wire::FileConflict>,
}

impl Relations {
    fn merge_overrides(&mut self, overrides: Relations) {
        self.rows
            .retain_mut(|row| !row.apply_cli_overrides(&overrides));
        self.requires.extend(overrides.requires);
        self.compatible.extend(overrides.compatible);
        self.conflicts.extend(overrides.conflicts);
        self.rows.extend(overrides.rows);
    }

    fn get(&self, kind: RelationKind) -> &BTreeMap<String, RelationValue> {
        match kind {
            RelationKind::Requires => &self.requires,
            RelationKind::Compatible => &self.compatible,
            RelationKind::Conflicts => &self.conflicts,
        }
    }

    fn get_mut(&mut self, kind: RelationKind) -> &mut BTreeMap<String, RelationValue> {
        match kind {
            RelationKind::Requires => &mut self.requires,
            RelationKind::Compatible => &mut self.compatible,
            RelationKind::Conflicts => &mut self.conflicts,
        }
    }

    /// 写入一条关系。插件目标用 GUID，普通文件冲突目标用文件名。
    fn insert(
        &mut self,
        kind: RelationKind,
        target: &str,
        value: RelationValue,
    ) -> Result<(), String> {
        let (target, value) = Self::validate(kind, target, value)?;
        let relations = self.get_mut(kind);
        if relations.contains_key(&target) {
            return Err(format!("{} 里的目标写了两次：{target}", kind.key()));
        }
        relations.insert(target, value);
        Ok(())
    }

    fn validate(
        kind: RelationKind,
        target: &str,
        value: RelationValue,
    ) -> Result<(String, RelationValue), String> {
        let value = match value {
            RelationValue::Detailed(mut details) => {
                relations_wire::validate_details(kind, "guid", target, &mut details)?;
                RelationValue::Detailed(details)
            }
            RelationValue::FileConflict { filepath, hash } => {
                if kind != RelationKind::Conflicts {
                    return Err("普通文件冲突只能写在 conflicts 关系表中".into());
                }
                let (filepath, hash) = validate_file_conflict(target, &filepath, hash.as_deref())?;
                RelationValue::FileConflict { filepath, hash }
            }
            value => value,
        };
        let target = match value {
            RelationValue::FileConflict { .. } => target.trim().to_owned(),
            _ => normalize_guid(target)?,
        };
        Ok((target, value))
    }
}

/// 当前地图某个版本区间的完整关系表。
struct VersionedMapRelations {
    version: String,
    relations: Relations,
}

impl VersionedMapRelations {
    fn new(version: &str, previous: &[Self]) -> Result<Self, String> {
        let version = canonical_spec(version)?;
        if version == "*" {
            return Err(
                "地图版本区间不能是不限版本（空串或 *）；请写成 >=1.0,<=2.0 等明确区间".into(),
            );
        }
        if previous.iter().any(|group| group.version == version) {
            return Err(format!("地图版本区间写了两次：{version}"));
        }
        Ok(Self {
            version,
            relations: Relations::default(),
        })
    }

    fn require_rules(&self) -> Result<(), String> {
        if self.relations.is_empty() {
            return Err(format!("地图版本区间 {} 至少需要一条关系", self.version));
        }
        Ok(())
    }

    fn validate_groups(&self) -> Result<(), String> {
        self.relations
            .validate_groups(&format!("relations.by_version ({})", self.version))
    }
}

/// 从命令行读到的「覆盖项」。
///
/// 先收集、再叠加到环境变量那份上：`--json` 模式完全不碰环境变量，所以不能
/// 一边解析参数一边读环境。
#[derive(Default)]
struct Overrides {
    names: Vec<(&'static str, String)>,
    groups: Vec<(&'static str, String)>,
    notes: Vec<(&'static str, String)>,
    note_files: Vec<(&'static str, String)>,
    note: Option<String>,
    asset: Option<String>,
    latest_mapset_version: Option<String>,
    asset_versions: Vec<toml::Value>,
    mapid: Option<String>,
    relations: Relations,
    version_groups: Vec<VersionedMapRelations>,
}

#[path = "../../../src-tauri/src/file_relation_hash.rs"]
mod file_relation_hash;
#[allow(dead_code)] // 本地安装身份编码仅供管理器使用。
#[path = "../../../src-tauri/src/map_identity.rs"]
mod map_identity;
mod paths;
mod relations_wire;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match convert::request(&arguments) {
        Ok(Some((target, path))) => return convert::run(target, path),
        Err(message) => return usage_error(message),
        Ok(None) => {}
    }
    let mut info_path: Option<String> = None;
    let mut print_path: Option<String> = None;
    let mut json_only = false;
    let mut overrides = Overrides::default();
    let mut arguments = std::env::args().skip(1).peekable();
    while let Some(argument) = arguments.next() {
        match argument.as_str() {
            // `--help` 走 stdout + 退出码 0：能被 CI 当正常输出收走，不触发失败
            "--help" | "-h" => {
                print!("{USAGE}");
                return ExitCode::SUCCESS;
            }
            "--json" => json_only = true,
            "--print" => {
                if print_path.is_some() {
                    return usage_error("--print 只能给一次");
                }
                let Some(path) = arguments.next() else {
                    return usage_error("--print 后面缺少 Release note 文件路径");
                };
                print_path = Some(path);
            }
            "--info" => {
                if info_path.is_some() {
                    return usage_error("--info 只能给一次");
                }
                let Some(path) = arguments.next() else {
                    return usage_error("--info 后面缺少 info 文件路径");
                };
                info_path = Some(path);
            }
            "--zh" | "--zh-tw" | "--en" | "--ko" | "--ja" => {
                let locale = match argument.as_str() {
                    "--zh" => "zh-CN",
                    "--zh-tw" => "zh-TW",
                    "--en" => "en",
                    "--ko" => "ko",
                    _ => "ja",
                };
                let Some(value) = arguments.next() else {
                    return usage_error(&format!("{argument} 后面缺少展示名"));
                };
                overrides.names.push((locale, value));
            }
            "--group-zh" | "--group-zh-tw" | "--group-en" | "--group-ko" | "--group-ja" => {
                let locale = match argument.as_str() {
                    "--group-zh" => "zh-CN",
                    "--group-zh-tw" => "zh-TW",
                    "--group-en" => "en",
                    "--group-ko" => "ko",
                    _ => "ja",
                };
                let Some(value) = arguments.next() else {
                    return usage_error(&format!("{argument} 后面缺少分组名"));
                };
                overrides.groups.push((locale, value));
            }
            "--note-zh" | "--note-zh-tw" | "--note-en" | "--note-ko" | "--note-ja" => {
                let locale = match argument.as_str() {
                    "--note-zh" => "zh-CN",
                    "--note-zh-tw" => "zh-TW",
                    "--note-en" => "en",
                    "--note-ko" => "ko",
                    _ => "ja",
                };
                let Some(value) = arguments.next() else {
                    return usage_error(&format!("{argument} 后面缺少说明文字"));
                };
                overrides.notes.push((locale, value));
            }
            value
                if NOTE_FILE_ARGS
                    .iter()
                    .any(|(argument, _)| *argument == value) =>
            {
                let locale = NOTE_FILE_ARGS
                    .iter()
                    .find(|(argument, _)| *argument == value)
                    .map(|(_, locale)| *locale)
                    .unwrap();
                let Some(path) = arguments.next() else {
                    return usage_error(&format!("{argument} 后面缺少说明文件路径"));
                };
                let text = match std::fs::read_to_string(&path) {
                    Ok(text) => text,
                    Err(error) => {
                        return content_error(&format!("读取说明文件失败：{path}：{error}"));
                    }
                };
                overrides.note_files.push((locale, text));
            }
            "--note" => {
                let Some(value) = arguments.next() else {
                    return usage_error("--note 后面缺少说明文字");
                };
                overrides.note = Some(value);
            }
            "--asset" => {
                let Some(value) = arguments.next() else {
                    return usage_error("--asset 后面缺少资产名模板");
                };
                overrides.asset = Some(value);
            }
            "--latest" => {
                let Some(value) = arguments.next_if(|s| !s.starts_with("--") && s != "-h") else {
                    return usage_error("--latest 后面缺少地图包版本号");
                };
                if value.trim().is_empty() {
                    return content_error("--latest 的地图包版本号不能为空");
                }
                overrides.latest_mapset_version = Some(value.trim().to_owned());
            }
            "--asset-version" => {
                let mut next_version = || arguments.next_if(|s| !s.starts_with("--") && s != "-h");
                let (Some(package), Some(info)) = (next_version(), next_version()) else {
                    return usage_error("--asset-version 需要 <地图包版本> <info版本>");
                };
                let (package, info) = (package.trim(), info.trim());
                if package.is_empty() || info.is_empty() {
                    return content_error("--asset-version 的两个版本号都不能为空");
                }
                overrides.asset_versions.push(asset_version(package, info));
            }
            "--mapid" => {
                if !overrides.relations.is_empty() || !overrides.version_groups.is_empty() {
                    return usage_error("当前地图的 --mapid 必须放在所有关系之前");
                }
                if overrides.mapid.is_some() {
                    return usage_error("当前地图只能指定一次 --mapid");
                }
                let Some(value) = arguments.next_if(|s| !s.starts_with("--") && s != "-h") else {
                    return usage_error("--mapid 后面缺少这张地图的显式 ID");
                };
                let Some(value) = map_identity::normalize(&value) else {
                    return content_error(map_identity::INVALID_MAP_ID);
                };
                overrides.mapid = Some(value);
            }
            "--relations-for" => {
                let Some(version) =
                    arguments.next_if(|next| !next.starts_with("--") && next != "-h")
                else {
                    return usage_error(
                        "--relations-for 后面缺少地图版本区间，例如 \">=1.0,<=2.0\"",
                    );
                };
                match VersionedMapRelations::new(&version, &overrides.version_groups) {
                    Ok(group) => overrides.version_groups.push(group),
                    Err(message) => return content_error(&message),
                }
            }
            "--requires" | "--compatible" | "--conflicts" => {
                let kind = match argument.as_str() {
                    "--requires" => RelationKind::Requires,
                    "--compatible" => RelationKind::Compatible,
                    _ => RelationKind::Conflicts,
                };
                let mut target = None;
                let mut version = None;
                let mut locations = Vec::new();
                let mut hash = None;
                let mut details = RelationDetails::default();
                while arguments.peek().is_some_and(|next| {
                    matches!(
                        next.as_str(),
                        "--guid"
                            | "--mapid"
                            | "--filename"
                            | "--version"
                            | "--location"
                            | "--hash"
                            | "--group"
                            | "--install-by-default"
                            | "--optional"
                    )
                }) {
                    let option = arguments.next().unwrap();
                    match option.as_str() {
                        "--guid" | "--mapid" | "--filename" => {
                            if target.is_some() {
                                return usage_error(
                                    "每条关系只能指定一次 --guid、--mapid 或 --filename",
                                );
                            }
                            let Some(name) =
                                arguments.next_if(|next| !next.starts_with("--") && next != "-h")
                            else {
                                return usage_error(&format!("{option} 后面缺少目标"));
                            };
                            target = Some((option.trim_start_matches("--").to_string(), name));
                        }
                        "--version" => {
                            if version.is_some() {
                                return usage_error("每条关系只能指定一次 --version");
                            }
                            version =
                                arguments.next_if(|next| !next.starts_with("--") && next != "-h");
                            if version.is_none() {
                                return usage_error("--version 后面缺少目标版本区间");
                            }
                        }
                        "--location" => {
                            let Some(location) =
                                arguments.next_if(|next| !next.starts_with("--") && next != "-h")
                            else {
                                return usage_error("--location 后面缺少目录");
                            };
                            locations.push(location);
                        }
                        "--hash" => {
                            if hash.is_some() {
                                return usage_error("每条关系只能指定一次 --hash");
                            }
                            hash =
                                arguments.next_if(|next| !next.starts_with("--") && next != "-h");
                            if hash.is_none() {
                                return usage_error("--hash 后面缺少 SHA-256");
                            }
                        }
                        "--group" => {
                            if details.group.is_some() {
                                return usage_error("每条关系只能指定一次 --group");
                            }
                            details.group =
                                arguments.next_if(|next| !next.starts_with("--") && next != "-h");
                            if details.group.is_none() {
                                return usage_error("--group 后面缺少依赖组名");
                            }
                        }
                        "--install-by-default" => details.install_by_default = Some(true),
                        "--optional" => details.optional = true,
                        _ => unreachable!(),
                    }
                }
                let Some((target, name)) = target else {
                    return usage_error(&format!(
                        "{argument} 需要明确的目标选项 --guid / --mapid / --filename"
                    ));
                };
                if target == "filename" && version.is_some() {
                    return usage_error("--filename 关系不接受 --version");
                }
                if target != "filename" && hash.is_some() {
                    return usage_error("--hash 只用于 --filename");
                }
                if target != "filename" && !locations.is_empty() && kind != RelationKind::Conflicts
                {
                    return usage_error(
                        "--location 只用于 conflicts，或 filename 的 requires/conflicts",
                    );
                }
                let relations = match overrides.version_groups.last_mut() {
                    Some(group) => &mut group.relations,
                    None => &mut overrides.relations,
                };
                details.version = version.unwrap_or_default();
                details.location = (!locations.is_empty()).then_some(locations);
                if let Err(message) = relations.insert_cli(kind, &target, &name, details, hash) {
                    return content_error(&message);
                }
            }
            other => return usage_error(&format!("未知参数：{other}")),
        }
    }
    if !overrides.asset_versions.is_empty() && (print_path.is_some() || json_only) {
        return usage_error("--asset-version 只用于 --info 生成 Release note");
    }
    if !overrides.version_groups.is_empty() && (print_path.is_some() || json_only) {
        return usage_error(
            "--relations-for 只用于 --info 生成 Release note，不能与 --print / --json 同时使用",
        );
    }
    if overrides.mapid.is_some() && print_path.is_some() {
        return usage_error("--mapid 不能与 --print 同时使用");
    }
    for group in &overrides.version_groups {
        if let Err(message) = group.require_rules() {
            return usage_error(&message);
        }
    }
    if let Some(path) = print_path {
        if info_path.is_some() || json_only {
            return usage_error("--print 与 --info / --json 不能同时使用");
        }
        return print_block(&path);
    }
    let Some(path) = info_path else {
        return usage_error("缺少参数：--info <info 文件路径>");
    };
    run(&path, json_only, overrides)
}

/// 读文件 → 解析 → 输出。
fn run(path: &str, json_only: bool, overrides: Overrides) -> ExitCode {
    let (declarations, mapid) = if json_only {
        (None, overrides.mapid)
    } else {
        let mut declarations = match Declarations::from_env() {
            Ok(declarations) => declarations,
            Err(message) => return content_error(&message),
        };
        if let Err(message) = declarations.apply(overrides) {
            return content_error(&message);
        }
        (Some(declarations), None)
    };
    let entries = match asset_bundle::read_bundle_metadata_file(std::path::Path::new(path)) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("解析失败：{path}：{}", describe(&error));
            return ExitCode::from(1);
        }
    };
    let mut documents = asset_bundle::metadata_documents(entries);
    let Some(declarations) = declarations else {
        let documents: Vec<_> = documents.collect();
        let Some(metadata) = documents
            .iter()
            .find_map(|(_, file)| asset_bundle::collect_level_set(file))
        else {
            return content_error(&describe(&asset_bundle::ParseError::MissingLevelSetInfo));
        };
        let resources = match paths::inspect(&documents) {
            Ok(resources) => resources,
            Err(error) => return content_error(&error),
        };
        return print_json(&metadata, resources, path, mapid);
    };
    let Some(metadata) = documents.find_map(|(_, file)| asset_bundle::collect_level_set(&file))
    else {
        return content_error(&describe(&asset_bundle::ParseError::MissingLevelSetInfo));
    };
    match render_block(&metadata, &declarations) {
        Ok(text) => {
            print!("{text}");
            ExitCode::SUCCESS
        }
        Err(message) => content_error(&message),
    }
}

/// 「info 里没有」的那些字段，已经按输出顺序整理好。
struct Declarations {
    /// `(语言键, 值)`，只含**显式写过**的项；缺的走 info 兜底。
    names: Vec<(&'static str, String)>,
    /// 分组名，语义与 `names` 相同（缺的走作者名兜底）。
    groups: Vec<(&'static str, String)>,
    /// 卡片说明的多语言表与单语言镜像（都可选）。
    notes: Vec<(&'static str, String)>,
    /// 从文件读取的卡片说明，保留首尾空白和换行。
    note_files: Vec<(&'static str, String)>,
    note: Option<String>,
    asset: Option<String>,
    latest_mapset_version: Option<String>,
    asset_versions: Vec<toml::Value>,
    mapid: Option<String>,
    relations: Relations,
    version_groups: Vec<VersionedMapRelations>,
}

impl Declarations {
    fn from_env() -> Result<Self, String> {
        if env_value("OC2_MAP_RELEASE_RELATIONS").is_some() {
            return Err(
                "不支持 OC2_MAP_RELEASE_RELATIONS；请用 --relations-for 声明地图版本区间的关系"
                    .into(),
            );
        }
        let mut names = Vec::new();
        for (env_key, locale) in NAME_ENV_KEYS {
            if let Some(value) = env_value(env_key) {
                names.push((locale, value));
            }
        }
        let mut groups = Vec::new();
        for (env_key, locale) in GROUP_ENV_KEYS {
            if let Some(value) = env_value(env_key) {
                groups.push((locale, value));
            }
        }
        let mut notes = Vec::new();
        for (env_key, locale) in NOTE_ENV_KEYS {
            if let Some(value) = env_value(env_key) {
                notes.push((locale, value));
            }
        }
        let note_files = Vec::new();
        let mut relations = Relations::default();
        for kind in RelationKind::ALL {
            read_env_relations(&mut relations, kind)?;
        }
        if let Some(raw) = env_value(RELATIONS_ENV) {
            let rows = serde_json::from_str(&raw)
                .map_err(|error| format!("{RELATIONS_ENV} 不是合法 JSON：{error}"))?;
            relations.rows = relations_wire::parse_rows(RELATIONS_ENV, rows)?;
        }
        Ok(Self {
            names,
            groups,
            notes,
            note_files,
            note: env_value("OC2_MAP_NOTE"),
            asset: env_value("OC2_MAP_ASSET"),
            latest_mapset_version: env_value("OC2_MAP_LATEST_VERSION"),
            asset_versions: Vec::new(),
            mapid: None,
            relations,
            version_groups: Vec::new(),
        })
    }

    /// 命令行覆盖环境变量：同名项以命令行为准，不同项合并。
    fn apply(&mut self, overrides: Overrides) -> Result<(), String> {
        for (locale, value) in overrides.names {
            match self.names.iter_mut().find(|(key, _)| *key == locale) {
                Some(slot) => slot.1 = value,
                None => self.names.push((locale, value)),
            }
        }
        for (locale, value) in overrides.groups {
            match self.groups.iter_mut().find(|(key, _)| *key == locale) {
                Some(slot) => slot.1 = value,
                None => self.groups.push((locale, value)),
            }
        }
        for (locale, value) in overrides.notes {
            match self.notes.iter_mut().find(|(key, _)| *key == locale) {
                Some(slot) => slot.1 = value,
                None => self.notes.push((locale, value)),
            }
        }
        for (locale, value) in overrides.note_files {
            match self.note_files.iter_mut().find(|(key, _)| *key == locale) {
                Some(slot) => slot.1 = value,
                None => self.note_files.push((locale, value)),
            }
        }
        if let Some(note) = overrides.note {
            self.note = Some(note);
        }
        if let Some(asset) = overrides.asset {
            self.asset = Some(asset);
        }
        if let Some(latest) = overrides.latest_mapset_version {
            self.latest_mapset_version = Some(latest);
        }
        self.asset_versions = overrides.asset_versions;
        self.mapid = overrides.mapid;
        self.relations.merge_overrides(overrides.relations);
        self.version_groups = overrides.version_groups;
        self.relations.validate_groups("relations.default")?;
        for group in &self.version_groups {
            group.validate_groups()?;
        }
        Ok(())
    }

    /// 没写展示名时用 info 里的名字兜底；显式写了就尊重作者（可能就是想改个更好读的）。
    fn name_for(&self, locale: &str) -> Option<&str> {
        self.names
            .iter()
            .find(|(key, _)| *key == locale)
            .map(|(_, value)| value.as_str())
    }

    fn group_for(&self, locale: &str) -> Option<&str> {
        self.groups
            .iter()
            .find(|(key, _)| *key == locale)
            .map(|(_, value)| value.as_str())
    }

    fn note_for(&self, locale: &str) -> Option<&str> {
        self.notes
            .iter()
            .find(|(key, _)| *key == locale)
            .map(|(_, value)| value.as_str())
    }

    fn note_file_for(&self, locale: &str) -> Option<&str> {
        self.note_files
            .iter()
            .find(|(key, _)| *key == locale)
            .map(|(_, value)| value.as_str())
    }
}

/// 读一种关系的环境变量（JSON 对象）。
fn read_env_relations(relations: &mut Relations, kind: RelationKind) -> Result<(), String> {
    let Some(raw) = env_value(kind.env_key()) else {
        return Ok(());
    };
    let object = match serde_json::from_str::<serde_json::Value>(&raw) {
        // 显式写 `{}` 是「这一种没有关系」，不是错误
        Ok(serde_json::Value::Object(object)) => object,
        Ok(_) => {
            return Err(format!(
                "{} 必须是 JSON 对象（形如 {{\"GUID\": \">=1.0\"}}），当前是：{raw}",
                kind.env_key()
            ));
        }
        Err(error) => {
            return Err(format!("{} 不是合法 JSON：{error}", kind.env_key()));
        }
    };
    for (target, value) in object {
        relations.insert(
            kind,
            &target,
            relation_from_json(kind.env_key(), &target, &value)?,
        )?;
    }
    Ok(())
}

/// 把 JSON 值翻成关系值：字符串是区间，对象是带高级字段的写法。
///
/// 不用 `serde(untagged)` 派生：那样「对象里写了错键」只会得到一句
/// `data did not match any variant`，作者看不出是哪个键写错了。
fn relation_from_json(
    source: &str,
    target: &str,
    value: &serde_json::Value,
) -> Result<RelationValue, String> {
    match value {
        serde_json::Value::String(spec) => Ok(RelationValue::Range(canonical_spec(spec)?)),
        serde_json::Value::Object(fields) => {
            if fields.contains_key("filepath") || fields.contains_key("hash") {
                let filepath = fields
                    .get("filepath")
                    .ok_or_else(|| format!("{source} 里 {target} 缺少 filepath"))?;
                let filepath = json_text(filepath, source, target, "filepath")?;
                let hash = fields
                    .get("hash")
                    .map(|value| json_text(value, source, target, "hash"))
                    .transpose()?;
                if let Some(unknown) = fields
                    .keys()
                    .find(|key| !matches!(key.as_str(), "filepath" | "hash"))
                {
                    return Err(format!(
                        "{source} 里 {target} 的 {unknown} 是未知文件冲突字段；只支持 filepath / hash"
                    ));
                }
                return Ok(RelationValue::FileConflict { filepath, hash });
            }
            let mut details = RelationDetails::default();
            // 旧的两端写法先收着：新版 `version` 与它们同时出现时按 version 处理
            let (mut min, mut max) = (String::new(), String::new());
            let mut explicit: Option<String> = None;
            for (key, field) in fields {
                match key.as_str() {
                    "version" => explicit = Some(json_text(field, source, target, key)?),
                    "min_version" => min = json_text(field, source, target, key)?,
                    "max_version" => max = json_text(field, source, target, key)?,
                    "prerelease" => {
                        details.prerelease = Some(json_bool(field, source, target, key)?)
                    }
                    "optional" => details.optional = json_bool(field, source, target, key)?,
                    "location" => {
                        details.location = Some(match field {
                            serde_json::Value::Array(paths) => paths
                                .iter()
                                .map(|path| json_text(path, source, target, key))
                                .collect::<Result<_, _>>()?,
                            path => vec![json_text(path, source, target, key)?],
                        });
                    }
                    other => {
                        return Err(format!(
                            "{source} 里 {target} 的 {other} 是未知字段；只支持 version / min_version / max_version / prerelease / optional / location"
                        ));
                    }
                }
            }
            if let Some(explicit) = explicit.filter(|text| !text.is_empty()) {
                if !min.is_empty() || !max.is_empty() {
                    eprintln!(
                        "提示：{source} 里的 {target} 同时写了 version 与 min_version/max_version，按 version 处理"
                    );
                }
                details.version = canonical_spec(&explicit)?;
            } else if !(min.is_empty() && max.is_empty()) {
                // 旧两端写法折成新表达式，与后端迁移共用同一条 `fold_bounds` 规则
                details.version = canonical_spec(&fold_bounds(&min, &max))?;
            }
            Ok(RelationValue::Detailed(details))
        }
        _ => Err(format!(
            "{source} 里 {target} 的值必须是字符串（version 表达式）或对象（高级写法）"
        )),
    }
}

fn json_text(
    value: &serde_json::Value,
    source: &str,
    guid: &str,
    key: &str,
) -> Result<String, String> {
    match value {
        serde_json::Value::String(text) => Ok(text.trim().to_string()),
        _ => Err(format!("{source} 里 {guid} 的 {key} 必须是字符串")),
    }
}

fn json_bool(
    value: &serde_json::Value,
    source: &str,
    guid: &str,
    key: &str,
) -> Result<bool, String> {
    match value {
        serde_json::Value::Bool(flag) => Ok(*flag),
        _ => Err(format!("{source} 里 {guid} 的 {key} 必须是 true / false")),
    }
}

/// 读一个环境变量；未设置或只有空白时当作没写。
fn env_value(key: &str) -> Option<String> {
    std::env::var(key)
        .ok()
        .map(|value| value.trim().to_string())
        .filter(|value| !value.is_empty())
}

/// 把作者写的 version 表达式规范成块里那一行文本。
///
/// 语法与解析都交给应用侧的 `version_range`（唯一实现），工具只负责「把写的
/// 东西原样落到块里、把写错的东西当场说清楚」。不在这里重写比较规则。
fn canonical_spec(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    let range = VersionRange::parse(text).map_err(|message| spec_error(text, &message))?;
    for clause in range.clauses() {
        check_version_token(&clause.version, text)?;
    }
    if range.is_any() {
        // 不限版本统一写成 `*`：空串在 shell 与拖放里最容易丢
        return Ok("*".to_string());
    }
    Ok(range.canonical())
}

/// 区间错误的提示。`~=` 是这一轮明确不支持的写法，要当场给出替代写法，
/// 否则作者只看到一句「解析失败」，得回头翻文档才知道该怎么改。
fn spec_error(raw: &str, message: &str) -> String {
    if message.contains("~=") || raw.contains("~=") {
        return format!(
            "不支持 `~=`（兼容某一段）的版本区间：{raw}；改写成明确的上下限，例如 >=1.0,<2.0"
        );
    }
    format!("版本区间 `{raw}` 不合法：{message}；示例：>=1.0 / >=1.0,<2.0 / ==1.2.3 / *")
}

/// 校验一个版本号片段。只做「一眼看得出不是版本」的拦截：
/// 真正的版本比较在管理器里（`releases::compare_release_versions`），
/// 这里不重写一套比较规则，只保证块里的值能被它读懂。
fn check_version_token(version: &str, whole: &str) -> Result<(), String> {
    if !version.chars().all(|character| {
        character.is_ascii_alphanumeric() || matches!(character, '.' | '-' | '_' | '+')
    }) {
        return Err(format!(
            "版本区间 `{whole}` 里的版本号含非法字符：{version}（只认字母、数字与 . _ - +）"
        ));
    }
    Ok(())
}

/// GUID 只做形状检查：空串与空格一定是写错了（空 GUID 的关系永远匹配不上任何插件）。
fn normalize_guid(raw: &str) -> Result<String, String> {
    let guid = raw.trim();
    if guid.is_empty() {
        return Err("GUID 不能为空".to_string());
    }
    if guid.chars().any(char::is_whitespace) {
        return Err(format!("GUID 里不能有空白字符：{guid}"));
    }
    Ok(guid.to_string())
}

const PLUGINS_DIR: &str = "BepInEx/plugins";

fn validate_plugin_filepath(raw: &str) -> Result<String, String> {
    let filepath = validate_relative_path(raw, "插件文件路径")?;
    let key = plugin_path_key(&filepath);
    let prefix = plugin_path_key(PLUGINS_DIR) + "/";
    let in_plugins = key.strip_prefix(&prefix);
    // DIYLevel can be installed directly in plugins or in a subdirectory.
    if in_plugins.is_none_or(|path| {
        let path = path.to_ascii_lowercase();
        path.starts_with("levels/")
            || path.contains("/levels/")
            || path.starts_with("vd6igvjvgue/disabled/")
    }) {
        return Err("文件关系只接受 BepInEx/plugins 下的文件（不含地图目录）".into());
    }
    Ok(filepath)
}

fn plugin_path_key(path: &str) -> String {
    if cfg!(windows) {
        path.to_lowercase()
    } else {
        path.to_owned()
    }
}

fn validate_file_conflict(
    filename: &str,
    filepath: &str,
    hash: Option<&str>,
) -> Result<(String, Option<String>), String> {
    let filename = filename.trim();
    check_relative_path(filename, "文件冲突的文件名")?;
    let filepath = validate_plugin_filepath(filepath)?;
    let is_mod_file = |path: &str| {
        let lower = path.to_ascii_lowercase();
        lower.ends_with(".dll") || lower.ends_with(".dll.disabled")
    };
    if filename.contains('/') || is_mod_file(filename) || is_mod_file(&filepath) {
        return Err("旧文件冲突只接受单个普通文件名及其路径（不含 DLL）".into());
    }
    if hash.is_none()
        && filepath
            .rsplit('/')
            .next()
            .is_none_or(|last| plugin_path_key(last) != plugin_path_key(filename))
    {
        return Err("未提供 hash 时，文件名必须与 filepath 的末尾文件名一致".into());
    }
    let hash = hash.map(str::trim);
    if hash.is_some_and(|value| {
        value.len() != 64 || !value.bytes().all(|byte| byte.is_ascii_hexdigit())
    }) {
        return Err("文件冲突的 hash 必须是 64 位十六进制 SHA-256".into());
    }
    Ok((filepath, hash.map(str::to_owned)))
}

fn validate_relative_path(raw: &str, label: &str) -> Result<String, String> {
    let path = raw.trim().replace('\\', "/");
    check_relative_path(&path, label)?;
    Ok(path)
}

fn check_relative_path(path: &str, label: &str) -> Result<(), String> {
    if path.is_empty()
        || path.contains(['\\', ':', '\0'])
        || path.split('/').any(|part| {
            part.is_empty()
                || part == "."
                || part == ".."
                || part.ends_with(['.', ' '])
                || part.chars().any(char::is_control)
        })
    {
        return Err(format!("{label} 必须是安全的相对路径"));
    }
    Ok(())
}

fn asset_version(package: &str, info: &str) -> toml::Value {
    let mut row = toml::Table::new();
    row.insert("mapset_version".into(), toml::Value::String(package.into()));
    if !info.is_empty() {
        row.insert("info_version".into(), toml::Value::String(info.into()));
    }
    toml::Value::Table(row)
}

/// 输出声明块。
fn render_block(
    metadata: &LevelSetMetadata,
    declarations: &Declarations,
) -> Result<String, String> {
    let name = metadata.name.trim();
    if name.is_empty() {
        // 身份是绑定判定的依据，空英文名等于这张图永远绑不上本地关卡集
        return Err("info 里的 levelSetName 是空的，无法生成身份字段".to_string());
    }
    if let Some(asset) = declarations.asset.as_deref()
        && !asset.contains("${version}")
    {
        /*
         * tag 模式的版本号只能从资产名里抽：模板里没有 `${version}`，管理器
         * 就一条版本都认不出来（表现为「这个 tag 里没有资产」）。在生成阶段
         * 拦下来，比让作者到管理器里才发现好。
         */
        return Err(format!(
            "资产名模板里必须包含 ${{version}} 占位符，当前是：{asset}"
        ));
    }
    if declarations.asset.is_none() {
        eprintln!(
            "提示：没有给资产名模板，块里不会写 asset 行（管理器会退回源文档条目的 asset_rules）"
        );
    }

    // 先按「输出顺序」收集 (键, 已转义的 TOML 值)，再统一对齐
    let mut lines: Vec<(String, String)> = Vec::new();
    lines.push(("level_set_name".to_string(), toml_string(name)));
    if let Some(name_zh) = metadata.name_zh.as_deref().map(str::trim)
        && !name_zh.is_empty()
    {
        lines.push(("level_set_name_zh".to_string(), toml_string(name_zh)));
    }
    lines.push(("author".to_string(), toml_string(metadata.author.trim())));
    let level_names = map_level_names::from_levels(&metadata.levels);
    if let Some(names) = map_level_names::render(&level_names) {
        lines.push(("level_names".to_string(), names));
    }

    /*
     * 展示名：参数/环境变量优先，没写就退回 info 里的中英名。
     *
     * 只有 zh-CN 与 en 有兜底：其余语言拿英文名硬填会让界面在韩语/日语下
     * 显示一张英文卡，不如不写（前端按语言回退链自己处理）。中文名缺失时
     * 整行也不写 —— 写成空串同样是「一张没有名字的卡」。
     */
    let fallback_zh = metadata
        .name_zh
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty());
    let fallback_names: [(&str, Option<&str>); 5] = [
        ("zh-CN", fallback_zh),
        ("zh-TW", None),
        ("en", Some(name)),
        ("ko", None),
        ("ja", None),
    ];
    for (locale, fallback) in fallback_names {
        let value = declarations
            .name_for(locale)
            .map(str::to_string)
            .or_else(|| fallback.map(str::to_string));
        if let Some(value) = value {
            lines.push((format!("name_i18n.{locale}"), toml_string(&value)));
        }
    }
    /*
     * 分组名：管理器按它把地图收进分桶树，块里没写时退回展示名 —— 那样每张图
     * 各自成一类，同一作者的十几张图在界面上是十几个只有一张的分组。默认取
     * 作者名正合适：一个作者的地图天然是一组，作者不用每张图手填一次；要按
     * 系列拆分时再用 `--group-*` 覆盖。
     *
     * 兜底同样只有 zh-CN 与 en（作者名一般不需要翻译，硬翻成韩日只会更糟）：
     * 作者名是空串时整行不写，让管理器回退到展示名，而不是写一个空分组名。
     */
    let author = metadata.author.trim();
    let author_default = (!author.is_empty()).then_some(author);
    let fallback_groups: [(&str, Option<&str>); 5] = [
        ("zh-CN", author_default),
        ("zh-TW", None),
        ("en", author_default),
        ("ko", None),
        ("ja", None),
    ];
    for (locale, fallback) in fallback_groups {
        let value = declarations
            .group_for(locale)
            .map(str::to_string)
            .or_else(|| fallback.map(str::to_string));
        if let Some(value) = value {
            lines.push((format!("group_i18n.{locale}"), toml_string(&value)));
        }
    }
    /*
     * 卡片说明：只写作者显式给的那几种语言，不从别的语言硬翻。缺的语言由
     * 前端回退链处理（zh-CN → 单语言镜像 → 任一可用），硬填只会让界面在
     * 该语言下显示一句错语言的说明。
     */
    if let Some(note) = declarations.note.as_deref().map(str::trim)
        && !note.is_empty()
    {
        lines.push(("note".to_string(), toml_string(note)));
    }
    for (_, locale) in NOTE_ENV_KEYS {
        if let Some(note) = declarations.note_file_for(locale) {
            lines.push((format!("note_i18n.{locale}"), toml_string(note)));
        } else if let Some(note) = declarations.note_for(locale).map(str::trim)
            && !note.is_empty()
        {
            lines.push((format!("note_i18n.{locale}"), toml_string(note)));
        }
    }
    for (_, locale) in NOTE_FILE_ARGS {
        if NOTE_ENV_KEYS.iter().any(|(_, known)| *known == locale) {
            continue;
        }
        if let Some(note) = declarations.note_file_for(locale) {
            lines.push((format!("note_i18n.{locale}"), toml_string(note)));
        }
    }
    if let Some(asset) = declarations.asset.as_deref() {
        lines.push(("asset".to_string(), toml_string(asset)));
    }
    if let Some(mapid) = declarations.mapid.as_deref() {
        lines.push(("mapid".into(), toml_string(mapid)));
    }
    if let Some(version) = &declarations.latest_mapset_version {
        lines.push(("latest_mapset_version".into(), toml_string(version)));
    }
    lines.push(("latest_info_version".into(), toml_string(&metadata.version)));
    if !declarations.asset_versions.is_empty() {
        lines.push((
            "asset_versions".into(),
            render_array(&declarations.asset_versions),
        ));
    }
    Ok(render_fields(
        lines,
        &declarations.relations,
        &declarations.version_groups,
    ))
}

// TOML table headers scope later fields, so all top-level values must go first.
fn render_fields(
    lines: Vec<(String, String)>,
    relations: &Relations,
    version_groups: &[VersionedMapRelations],
) -> String {
    let mut default_relations = String::new();
    relations.render(&mut default_relations, "relations.default");
    let width = lines
        .iter()
        .map(|(key, _)| key.chars().count())
        .max()
        .unwrap_or(0);
    let mut block = String::from("<!-- oc2-map\n");
    for (key, value) in lines {
        let padding = " ".repeat(width - key.chars().count() + 1);
        block.push_str(&format!("{key}{padding}= {value}\n"));
    }
    block.push_str(&default_relations);
    for group in version_groups {
        block.push_str(&format!(
            "\n[[relations.by_version]]\nversion = {}\n",
            toml_string(&group.version)
        ));
        group.relations.render(&mut block, "relations.by_version");
    }
    block.push_str("-->\n");
    block
}

fn render_array(rows: &[toml::Value]) -> String {
    let rows = rows
        .iter()
        .map(render_field_value)
        .collect::<Vec<_>>()
        .join(", ");
    format!("[{rows}]")
}

fn render_relation_details(details: &RelationDetails) -> Vec<String> {
    let mut parts = Vec::new();
    if !details.version.is_empty() {
        parts.push(format!("version = {}", toml_string(&details.version)));
    }
    if let Some(flag) = details.prerelease {
        parts.push(format!("prerelease = {flag}"));
    }
    if details.optional {
        parts.push("optional = true".to_string());
    }
    if let Some(group) = details.group.as_deref() {
        parts.push(format!("group = {}", toml_string(group)));
    }
    if let Some(flag) = details.install_by_default {
        parts.push(format!("install_by_default = {flag}"));
    }
    if let Some(locations) = details.location.as_deref() {
        let values = locations
            .iter()
            .map(|path| toml_string(path))
            .collect::<Vec<_>>();
        parts.push(format!("location = [{}]", values.join(", ")));
    }
    parts
}

// ---------------------------------------------------------------------------
// `--print`：回读别人写好的声明块
// ---------------------------------------------------------------------------

/// 回读出来的一份块内容。
///
/// 标量字段保留作者书写顺序：`--print` 只做「校验 + 重排」，不该顺手改掉别人的
/// 字段顺序（那样 diff 里全是噪音，作者以后就不敢用这个功能了）。
struct ParsedBlock {
    /// 字段按原顺序保存，渲染时统一格式化。
    fields: Vec<(String, toml::Value)>,
    relations: Relations,
    version_groups: Vec<VersionedMapRelations>,
}

/// 块里允许出现的标量字段。
fn is_block_string_key(key: &str) -> bool {
    matches!(
        key,
        "level_set_name"
            | "level_set_name_zh"
            | "author"
            | "note"
            | "asset"
            | "mapid"
            | "latest_mapset_version"
            | "latest_info_version"
    )
}

fn kind_from_key(key: &str) -> Option<RelationKind> {
    RelationKind::ALL.into_iter().find(|kind| kind.key() == key)
}

/// `--print`：解析文件里的声明块并按统一格式重新输出（只读，不改文件）。
fn print_block(path: &str) -> ExitCode {
    let text = match std::fs::read_to_string(path) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("读取失败：{path}：{error}");
            return ExitCode::from(1);
        }
    };
    match parse_block(&text) {
        Ok(block) => {
            print!("{}", render_parsed(&block));
            ExitCode::SUCCESS
        }
        Err(message) => content_error(&format!("{path}：{message}")),
    }
}

/// 从一份 Release note 里抽出 `<!-- oc2-map -->` 块并解析。
///
/// 手写的块经常带注释与空行，这里都放过；但字段、表头、值形态一律按契约校验 ——
/// 回读的价值就是「作者发布前先发现块是坏的」，而不是把坏块美化一遍发出去。
fn parse_block(text: &str) -> Result<ParsedBlock, String> {
    let text = text.trim_start_matches('\u{feff}');
    let start = text
        .find("<!-- oc2-map")
        .ok_or_else(|| "没有找到 `<!-- oc2-map` 声明块".to_string())?;
    let rest = &text[start + "<!-- oc2-map".len()..];
    let end = rest
        .find("-->")
        .ok_or_else(|| "声明块缺少结尾的 `-->`".to_string())?;
    let body = &rest[..end];

    let mut block = ParsedBlock {
        fields: Vec::new(),
        relations: Relations::default(),
        version_groups: Vec::new(),
    };
    let document: toml_edit::Document = body
        .parse()
        .map_err(|error: toml_edit::TomlError| error.to_string())?;
    relation_tables::check_note_tables(document.as_table())?;
    let mut table: toml::Table =
        toml_edit::de::from_document(document).map_err(|error| error.to_string())?;
    relation_tables::unpack(&mut table, relation_tables::MAP)?;
    if table
        .get("level_set_name")
        .and_then(toml::Value::as_str)
        .is_none_or(|name| name.trim().is_empty())
    {
        return Err("oc2-map 块缺少 level_set_name".to_string());
    }
    for (key, value) in table {
        if key == "release_relations" {
            block.version_groups = relations_wire::parse_version_groups(value)?;
        } else if block.relations.read_note_field(&key, &value)? {
            continue;
        } else if matches!(key.as_str(), "name_i18n" | "group_i18n" | "note_i18n") {
            let entries = value
                .as_table()
                .ok_or_else(|| format!("{key} 必须是语言表"))?;
            for (locale, text) in entries {
                if locale.is_empty() || !text.is_str() {
                    return Err(format!("{key} 的语言键必须非空，值必须是字符串"));
                }
                let value = text.as_str().unwrap();
                let locale_key = if locale
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
                {
                    locale.clone()
                } else {
                    toml_string(locale)
                };
                block.fields.push((
                    format!("{key}.{locale_key}"),
                    toml::Value::String(value.to_owned()),
                ));
            }
        } else if is_block_string_key(&key) && value.is_str() {
            let value = if key == "mapid" {
                toml::Value::String(
                    map_identity::normalize(value.as_str().unwrap())
                        .ok_or(map_identity::INVALID_MAP_ID)?,
                )
            } else {
                value
            };
            block.fields.push((key, value));
        } else if matches!(key.as_str(), "level_names" | "asset_versions") && value.is_array() {
            let allowed: &[&str] = if key == "level_names" {
                &["name", "name_zh"]
            } else {
                &["mapset_version", "info_version"]
            };
            if !value.as_array().unwrap().iter().all(|row| {
                row.as_table().is_some_and(|fields| {
                    !fields.is_empty()
                        && fields
                            .iter()
                            .all(|(key, value)| allowed.contains(&key.as_str()) && value.is_str())
                })
            }) {
                return Err(format!(
                    "{key} 必须是字符串字段 `{}` / `{}` 组成的表数组",
                    allowed[0], allowed[1]
                ));
            }
            block.fields.push((key, value));
        } else {
            return Err(format!("块里出现未知字段或字段类型无效：`{key}`"));
        }
    }
    block.relations.validate_groups("relations.default")?;
    Ok(block)
}

fn render_field_value(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => toml_string(text),
        toml::Value::Array(rows) => render_array(rows),
        toml::Value::Table(fields) => {
            let fields = fields
                .iter()
                .map(|(key, value)| format!("{key} = {}", render_field_value(value)))
                .collect::<Vec<_>>()
                .join(", ");
            format!("{{ {fields} }}")
        }
        _ => unreachable!("parse_block only accepts strings and arrays of string tables"),
    }
}

/// 重新输出一份回读到的块。
fn render_parsed(block: &ParsedBlock) -> String {
    let lines: Vec<(String, String)> = block
        .fields
        .iter()
        .map(|(key, value)| (key.clone(), render_field_value(value)))
        .collect();
    render_fields(lines, &block.relations, &block.version_groups)
}

/// JSON facts retain original identity keys and add metadata/resource declarations.
fn print_json(
    metadata: &LevelSetMetadata,
    resources: paths::ResourcePaths,
    path: &str,
    mapid: Option<String>,
) -> ExitCode {
    let mut payload = match serde_json::to_value(metadata) {
        Ok(value) => value,
        Err(error) => return content_error(&error.to_string()),
    };
    let object = payload.as_object_mut().unwrap();
    object.insert(
        "latest_info_version".into(),
        serde_json::json!(metadata.version),
    );
    if let Some(mapid) = mapid {
        object.insert("mapid".into(), serde_json::json!(mapid));
    }
    let level_names = map_level_names::from_levels(&metadata.levels);
    match serde_json::to_value(&level_names) {
        Ok(value) => {
            object.insert("level_names".to_owned(), value);
        }
        Err(error) => return content_error(&error.to_string()),
    }
    object.extend(
        serde_json::to_value(resources)
            .unwrap()
            .as_object()
            .unwrap()
            .clone(),
    );
    object.insert(
        "local_folder_name".into(),
        serde_json::json!(
            std::path::Path::new(path)
                .parent()
                .and_then(|p| p.file_name())
                .map(|v| v.to_string_lossy())
        ),
    );
    match serde_json::to_string(&payload) {
        Ok(json) => {
            println!("{json}");
            ExitCode::SUCCESS
        }
        // Keep serialization failures explicit.
        Err(error) => {
            eprintln!("输出序列化失败：{error}");
            ExitCode::from(1)
        }
    }
}

/// 把一个值写成 TOML 基本字符串（含引号）。
///
/// 作者名与资产名都是自由文本，可能带引号或反斜杠；直接拼 `"{}"` 会得到
/// 一份语法非法的块，而失败现场是「管理器解析这个 Release 时整条报错」。
fn toml_string(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for character in value.chars() {
        match character {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            control if (control as u32) < 0x20 || control == '\u{7f}' => {
                out.push_str(&format!("\\u{:04X}", control as u32));
            }
            other => out.push(other),
        }
    }
    out.push('"');
    out.replace("-->", "--\\u003E")
}

/// 把解析错误翻成人话。
///
/// 不用 `ParseError` 的 `Display`：它输出的是前端用的 tag
/// （`assetBundle.corrupt?reason=…`），命令行里读不懂。这里的 `locale_tag`
/// 模块仍然必须存在 —— `Display` 的 impl 引用了它。
fn describe(error: &ParseError) -> String {
    match error {
        ParseError::NotABundle => {
            "不是 UnityFS 文件（DIYLevel 导出的 info 才是 AssetBundle）".to_string()
        }
        ParseError::Corrupt(reason) => format!("文件结构损坏或暂不支持：{reason}"),
        ParseError::MissingLevelSetInfo => {
            "文件里没有关卡集信息（没找到 LevelSetInfoSO 对象）".to_string()
        }
        ParseError::Io(error) => format!("读取或解压失败：{error}"),
    }
}

/// 参数形式错误（退出码 2）：后面跟整段用法，避免用户再猜一次。
fn usage_error(message: &str) -> ExitCode {
    eprintln!("{message}\n");
    eprint!("{USAGE}");
    ExitCode::from(2)
}

/// 参数内容有误（退出码 1）：参数形式是对的，是值本身不合法。
fn content_error(message: &str) -> ExitCode {
    eprintln!("{message}");
    ExitCode::from(1)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metadata() -> LevelSetMetadata {
        LevelSetMetadata {
            name: "GAODA".to_string(),
            name_zh: Some("胡闹达学".to_string()),
            author: "GAODA".to_string(),
            version: "0.3.1".to_string(),
            uid: String::new(),
            base_uid: None,
            levels: Vec::new(),
        }
    }

    fn declarations() -> Declarations {
        Declarations {
            names: Vec::new(),
            groups: Vec::new(),
            notes: Vec::new(),
            note_files: Vec::new(),
            note: None,
            asset: None,
            latest_mapset_version: None,
            asset_versions: Vec::new(),
            mapid: None,
            relations: Relations::default(),
            version_groups: Vec::new(),
        }
    }

    fn range(text: &str) -> RelationValue {
        RelationValue::Range(text.to_string())
    }

    /// 把块拆成「字段名 → 右值」。
    ///
    /// 断言用字段映射而不是整行字符串：对齐宽度随最长键名变化，写死空格数的
    /// 断言会在加字段时集体失败，而真正要守的是「键对不对、值对不对」。
    fn block_fields(block: &str) -> Vec<(String, String)> {
        block
            .strip_prefix("<!-- oc2-map\n")
            .and_then(|rest| rest.strip_suffix("-->\n"))
            .expect("块应以 <!-- oc2-map 开头、--> 结尾")
            .lines()
            .take_while(|line| !line.starts_with("[["))
            .filter(|line| !line.trim().is_empty())
            .map(|line| {
                let (key, value) = line.split_once(" = ").expect(line);
                (key.trim().to_string(), value.to_string())
            })
            .collect()
    }

    fn field<'a>(fields: &'a [(String, String)], key: &str) -> &'a str {
        fields
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.as_str())
            .unwrap_or_else(|| panic!("缺字段：{key}"))
    }

    /// version 表达式规范化：写进去的文本必须能被自己再读一遍。
    #[test]
    fn specs_canonicalize_round_trip() {
        let cases = [
            (">=0.10.0", ">=0.10.0"),
            ("<=2.0", "<=2.0"),
            (">=1.0,<2.0", ">=1.0,<2.0"),
            (">=1.0, <=2.0", ">=1.0,<=2.0"),
            (">1.0", ">1.0"),
            ("<2.0", "<2.0"),
            ("!=1.2.3", "!=1.2.3"),
            ("*", "*"),
            ("", "*"),
            ("=1.2.3", "==1.2.3"),
            ("==1.2.3", "==1.2.3"),
            // 四段 beta 写法与带连字符的预发布号都要原样保留
            (">=1.8.7.2", ">=1.8.7.2"),
            (">=1.8.7-beta.2", ">=1.8.7-beta.2"),
        ];
        for (raw, expected) in cases {
            let canonical = canonical_spec(raw).expect(raw);
            assert_eq!(canonical, expected, "{raw}");
            assert_eq!(
                canonical_spec(&canonical).expect(&canonical),
                canonical,
                "{raw}"
            );
        }
    }

    #[test]
    fn malformed_specs_are_rejected() {
        for raw in [">=1.0,", ",>=1.0", ">=", ">=1.0,*", ">=1.0|2", "> = 1.0"] {
            assert!(canonical_spec(raw).is_err(), "应当拒绝：{raw:?}");
        }
        // `~=` 明确不支持：错误里必须直接给出替代写法，别让作者回头翻文档
        let error = canonical_spec("~=1.2").unwrap_err();
        assert!(error.contains(">=1.0,<2.0"), "{error}");
    }

    /// 三种关系按 requires → compatible → conflicts 输出，且互不吞掉。
    #[test]
    fn all_three_relation_kinds_render() {
        let mut declarations = declarations();
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        declarations
            .relations
            .insert(
                RelationKind::Compatible,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0,<=0.11.9"),
            )
            .unwrap();
        declarations
            .relations
            .insert(
                RelationKind::Conflicts,
                "com.ch3ngyz.plugin.HostUtilities",
                range("*"),
            )
            .unwrap();

        let block = render_block(&metadata(), &declarations).unwrap();
        let (_, tables) = block
            .split_once("\n\n[[relations.default.rules]]\n")
            .unwrap();
        assert_eq!(
            tables,
            r#"kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"

[[relations.default.rules]]
kind = "compatible"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0,<=0.11.9"

[[relations.default.rules]]
kind = "conflicts"
guid = "com.ch3ngyz.plugin.HostUtilities"
version = "*"
-->
"#
        );
    }

    /// 高级写法：`prerelease` 与 `optional` 保留为布尔值。
    #[test]
    fn detailed_relation_values_render_as_booleans() {
        let mut declarations = declarations();
        declarations
            .relations
            .insert(
                RelationKind::Conflicts,
                "com.ch3ngyz.plugin.HostUtilities",
                RelationValue::Detailed(RelationDetails {
                    prerelease: Some(true),
                    ..Default::default()
                }),
            )
            .unwrap();
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "com.bepis.bepinex.configurationmanager",
                RelationValue::Detailed(RelationDetails {
                    optional: true,
                    ..Default::default()
                }),
            )
            .unwrap();
        let block = render_block(&metadata(), &declarations).unwrap();
        let (_, tables) = block
            .split_once("\n\n[[relations.default.rules]]\n")
            .unwrap();
        assert_eq!(
            tables,
            r#"kind = "requires"
guid = "com.bepis.bepinex.configurationmanager"
optional = true

[[relations.default.rules]]
kind = "conflicts"
guid = "com.ch3ngyz.plugin.HostUtilities"
prerelease = true
-->
"#
        );
    }

    #[test]
    fn rule_without_version_remains_unversioned() {
        let note = "<!-- oc2-map\nlevel_set_name = 'X'\n[[relations.default.rules]]\nkind = 'requires'\nguid = 'a.b'\n-->\n";
        let rendered = render_parsed(&parse_block(note).unwrap());
        let (_, tables) = rendered
            .split_once("\n\n[[relations.default.rules]]\n")
            .unwrap();
        assert_eq!(
            tables,
            r#"kind = "requires"
guid = "a.b"
-->
"#
        );
    }

    /// `optional` 只属于 requires：写错在生成阶段就报错，别等管理器校验。
    #[test]
    fn optional_is_rejected_for_non_requirements() {
        let mut relations = Relations::default();
        let error = relations
            .insert(
                RelationKind::Compatible,
                "com.example.dep",
                RelationValue::Detailed(RelationDetails {
                    optional: true,
                    ..Default::default()
                }),
            )
            .unwrap_err();
        assert!(error.contains("optional"), "{error}");
    }

    /// 同一个 GUID 在同一种关系里写两遍是配置错误。
    #[test]
    fn duplicate_guid_in_one_kind_is_rejected() {
        let mut relations = Relations::default();
        relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        let error = relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.11.0"),
            )
            .unwrap_err();
        assert!(error.contains("两次"), "{error}");
    }

    /// 展示名兜底：没写就用 info 的中英名，写了就用写的。
    #[test]
    fn names_fall_back_to_info() {
        let mut declarations = declarations();
        declarations.set_name_for_test("en", "GAODA (2 levels)");
        let block = render_block(&metadata(), &declarations).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "name_i18n.zh-CN"), "\"胡闹达学\"");
        assert_eq!(field(&fields, "name_i18n.en"), "\"GAODA (2 levels)\"");
    }

    /// 分组名默认取作者名：同一作者的多张图在管理器里收进同一组。
    #[test]
    fn groups_default_to_author() {
        let block = render_block(&metadata(), &declarations()).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "group_i18n.zh-CN"), "\"GAODA\"");
        assert_eq!(field(&fields, "group_i18n.en"), "\"GAODA\"");
        // 展示名仍是关卡名，两者互不影响
        assert_eq!(field(&fields, "name_i18n.zh-CN"), "\"胡闹达学\"");
        assert_eq!(field(&fields, "name_i18n.en"), "\"GAODA\"");
    }

    /// 显式给了分组名就只覆盖那一种语言，其余语言继续用作者名兜底。
    #[test]
    fn explicit_group_overrides_one_locale() {
        let mut declarations = declarations();
        declarations.set_group_for_test("zh-CN", "胡闹达学系列");
        let block = render_block(&metadata(), &declarations).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "group_i18n.zh-CN"), "\"胡闹达学系列\"");
        assert_eq!(field(&fields, "group_i18n.en"), "\"GAODA\"");
    }

    /// 作者名是空的就不写分组名：空串等于一组没有名字的地图，不如让管理器回退展示名。
    #[test]
    fn groups_are_skipped_without_author() {
        let mut metadata = metadata();
        metadata.author = "   ".to_string();
        let block = render_block(&metadata, &declarations()).unwrap();
        assert!(!block.contains("group_i18n."), "{block}");
    }

    /// 卡片说明只写作者显式给的语言：没给就不写，空白视同没给。
    #[test]
    fn notes_are_only_written_when_given() {
        let mut declarations = declarations();
        let block = render_block(&metadata(), &declarations).unwrap();
        assert!(!block.contains("note_i18n."), "{block}");

        declarations.set_note_for_test("zh-CN", "共 2 张关卡。");
        declarations.set_note_for_test("en", "2 levels.");
        declarations.set_note_for_test("ko", "   ");
        let block = render_block(&metadata(), &declarations).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "note_i18n.zh-CN"), "\"共 2 张关卡。\"");
        assert_eq!(field(&fields, "note_i18n.en"), "\"2 levels.\"");
        assert!(fields.iter().all(|(key, _)| key != "note_i18n.ko"));
    }

    /// 文件说明保留首尾空白和换行，并按语言写入声明块。
    #[test]
    fn note_file_content_is_not_trimmed() {
        let mut declarations = declarations();
        declarations
            .note_files
            .push(("de", "  Erste Zeile  \nZweite Zeile\n".to_string()));
        let block = render_block(&metadata(), &declarations).unwrap();
        assert_eq!(
            field(&block_fields(&block), "note_i18n.de"),
            r#""  Erste Zeile  \nZweite Zeile\n""#
        );
    }

    /// 单语言 `note` 排在多语言表前面：它只是兜底，具体语言是更准的那份。
    #[test]
    fn note_mirror_precedes_locales() {
        let mut declarations = declarations();
        declarations.note = Some("2 levels.".to_string());
        declarations.set_note_for_test("zh-CN", "共 2 张关卡。");
        let block = render_block(&metadata(), &declarations).unwrap();
        let fields = block_fields(&block);
        let mirror = fields.iter().position(|(key, _)| key == "note").unwrap();
        let localized = fields
            .iter()
            .position(|(key, _)| key == "note_i18n.zh-CN")
            .unwrap();
        assert!(mirror < localized, "{block}");
    }

    /// 资产模板没有 `${version}` 就生成失败（tag 模式会一条版本都认不出来）。
    #[test]
    fn asset_template_requires_version_placeholder() {
        let mut declarations = declarations();
        declarations.asset = Some("daxue.zip".to_string());
        let error = render_block(&metadata(), &declarations).unwrap_err();
        assert!(error.contains("${version}"), "{error}");
    }

    /// 生成的块里只出现已知字段，且每行都能拆成 `键 = 值`（TOML 行形状）。
    #[test]
    fn block_fields_are_known_and_well_formed() {
        let mut declarations = declarations();
        declarations.asset = Some("daxue_v${version}.zip".to_string());
        declarations
            .asset_versions
            .push(asset_version("0.3.2", "0.3.1"));
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        let block = render_block(&metadata(), &declarations).unwrap();
        for (key, _) in block_fields(&block) {
            assert!(
                [
                    "level_set_name",
                    "level_set_name_zh",
                    "author",
                    "name_i18n.zh-CN",
                    "name_i18n.en",
                    "group_i18n.zh-CN",
                    "group_i18n.en",
                    "asset",
                    "latest_mapset_version",
                    "latest_info_version",
                    "asset_versions",
                ]
                .contains(&key.as_str()),
                "未知字段：{key}"
            );
        }
    }

    /// 环境变量的 JSON 两种值形态都要能读，旧的两端写法折成 version。
    #[test]
    fn json_relation_values_accept_both_forms() {
        let text = relation_from_json(
            "OC2_MAP_REQUIRES",
            "dev.gua.overcooked.diylevel",
            &serde_json::json!(">=0.10.0,<0.12.0"),
        )
        .unwrap();
        assert_eq!(text, range(">=0.10.0,<0.12.0"));

        let version = relation_from_json(
            "OC2_MAP_CONFLICTS",
            "oc2.oc2diylevelruntimewloader",
            &serde_json::json!({ "version": ">=4.0.0", "prerelease": true }),
        )
        .unwrap();
        assert_eq!(
            version,
            RelationValue::Detailed(RelationDetails {
                version: ">=4.0.0".into(),
                prerelease: Some(true),
                ..Default::default()
            })
        );

        // 旧两端写法读进来折成 version，输出里不再出现 min_version
        let legacy = relation_from_json(
            "OC2_MAP_CONFLICTS",
            "oc2.oc2diylevelruntimewloader",
            &serde_json::json!({ "min_version": "4.0.0", "max_version": "4.9.0" }),
        )
        .unwrap();
        assert_eq!(
            legacy,
            RelationValue::Detailed(RelationDetails {
                version: ">=4.0.0,<=4.9.0".into(),
                ..Default::default()
            })
        );

        // 两者同时出现：按 version 处理，不偷偷合并两端
        let explicit = relation_from_json(
            "OC2_MAP_CONFLICTS",
            "oc2.oc2diylevelruntimewloader",
            &serde_json::json!({ "version": ">=5.0.0", "min_version": "4.0.0" }),
        )
        .unwrap();
        assert_eq!(
            explicit,
            RelationValue::Detailed(RelationDetails {
                version: ">=5.0.0".into(),
                ..Default::default()
            })
        );

        let error = relation_from_json(
            "OC2_MAP_CONFLICTS",
            "oc2.oc2diylevelruntimewloader",
            &serde_json::json!({ "min_verison": "4.0.0" }),
        )
        .unwrap_err();
        assert!(error.contains("min_verison"), "{error}");

        let invalid = RelationValue::Detailed(RelationDetails {
            location: Some(vec!["BepInEx/plugins/Legacy".into()]),
            ..Default::default()
        });
        let mut relations = Relations::default();
        assert!(
            relations
                .insert(RelationKind::Requires, "example.dep", invalid)
                .is_err()
        );
        let invalid = RelationValue::Detailed(RelationDetails {
            optional: true,
            ..Default::default()
        });
        assert!(
            relations
                .insert(RelationKind::Conflicts, "example.dep", invalid)
                .is_err()
        );
        let dependency = RelationValue::Detailed(RelationDetails {
            prerelease: Some(true),
            ..Default::default()
        });
        assert!(
            relations
                .insert(RelationKind::Requires, "example.dep", dependency)
                .is_ok()
        );
    }

    #[test]
    fn file_conflicts_and_guid_locations_match_manager_toml() {
        let example = include_str!("../../../src-tauri/resources/examples/map-release-note.md");
        // The published example no longer needs a legacy rule; explicitly exercise one here.
        let note = example.replacen(
            "\n-->",
            r#"
[[relations.default.file_conflicts]]
filename = "common-legacy"
filepath = "BepInEx/plugins/Legacy/common-legacy"
hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
-->"#,
            1,
        );
        let parsed = parse_block(&note).expect("管理器示例和旧路径冲突应可回读");
        let rendered = render_parsed(&parsed);
        assert!(rendered.contains(
            r#"filepath = "BepInEx/plugins/Legacy/common-legacy"
hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef""#
        ));
        assert!(rendered.contains(
            r#"guid = "com.example.legacyloader"
version = "<2.0"
location = ["BepInEx/plugins/Legacy"]"#
        ));
        assert_eq!(
            parsed
                .fields
                .iter()
                .find(|(key, _)| key == "level_names")
                .unwrap()
                .1
                .as_array()
                .unwrap()
                .len(),
            2
        );
        assert!(parsed.fields.iter().any(|(key, _)| key == "asset_versions"));

        assert!(
            rendered.contains("[[relations.default.file_conflicts]]\nfilename = \"common-legacy\""),
            "{rendered}"
        );
        let again = parse_block(&rendered).expect("重排后的管理器格式应可再次读取");
        assert_eq!(render_parsed(&again), rendered);
    }

    #[test]
    fn print_preserves_manager_file_conflict_arrays_and_only_projects_equivalent_rows() {
        let hash = "AB".repeat(32);
        let note = format!(
            r#"<!-- oc2-map
level_set_name = "X"
[[relations.default.file_conflicts]]
filename = "file?.json"
filepath = "BepInEx/plugins/file?.json"

[[relations.default.file_conflicts]]
filename = "plain.json"
filepath = "BepInEx/plugins/plain.json"

[[relations.default.file_conflicts]]
filename = "moved.json"
filepath = "BepInEx/plugins/One/layout.json"
hash = "{hash}"

[[relations.default.file_conflicts]]
filename = "moved.json"
filepath = "BepInEx/plugins/Two/layout.json"
hash = "{hash}"

-->
"#
        );
        let rendered = render_parsed(&parse_block(&note).unwrap());
        assert!(rendered.contains(
            r#"kind = "conflicts"
filename = "plain.json"
location = ["BepInEx/plugins"]"#
        ));
        assert!(
            rendered
                .contains("filename = \"file?.json\"\nfilepath = \"BepInEx/plugins/file?.json\"")
        );
        assert_eq!(rendered.matches(&hash).count(), 2);
        let parsed = parse_block(&rendered).unwrap();
        assert_eq!(parsed.relations.file_conflicts.len(), 3);
        assert_eq!(render_parsed(&parsed), rendered);
    }

    #[test]
    fn file_conflicts_are_rejected_outside_conflicts_and_outside_plugins() {
        let file = RelationValue::FileConflict {
            filepath: "BepInEx/plugins/common-old".to_string(),
            hash: None,
        };
        let mut relations = Relations::default();
        assert!(
            relations
                .insert(RelationKind::Requires, "example.base", file.clone())
                .is_err()
        );
        assert!(
            relations
                .insert(RelationKind::Conflicts, "common-old", file)
                .is_ok()
        );
        for (filename, filepath) in [
            ("outside", "BepInEx/patchers/outside"),
            ("info", "BepInEx/plugins/levels/Map/info"),
            ("info", "BepInEx/plugins/OC2DIYLevel/levels/Map/info"),
            ("info", "BepInEx/plugins/nested/DIYLevel/Levels/Map/info"),
            ("common-old", "BepInEx/plugins/../common-old"),
            ("plugin.dll", "BepInEx/plugins/plugin.dll"),
            ("alias", "BepInEx/plugins/plugin.DLL.DISABLED"),
            ("alias", "BepInEx/plugins/common-old"),
        ] {
            assert!(
                validate_file_conflict(filename, filepath, None).is_err(),
                "应拒绝路径：{filepath}"
            );
        }
        let filepath = "BepInEx/plugins/common-old";
        for hash in ["", "abcd", &"g".repeat(64)] {
            assert!(validate_file_conflict("common-old", filepath, Some(hash)).is_err());
        }
        assert!(validate_file_conflict("alias", filepath, Some(&"AB".repeat(32))).is_ok());
        assert!(
            validate_file_conflict(
                "alias",
                "BepInEx/plugins/plugin.dll",
                Some(&"AB".repeat(32))
            )
            .is_err()
        );
    }

    #[test]
    fn print_accepts_group_i18n() {
        let note = "<!-- oc2-map\nlevel_set_name = \"GAODA\"\nauthor = \"GAODA\"\ngroup_i18n.zh-CN = \"胡闹达学系列\"\ngroup_i18n.en = \"GAODA\"\n-->\n";
        let parsed = parse_block(note).expect("group_i18n 应当能回读");
        let rendered = render_parsed(&parsed);
        assert!(
            rendered.contains("group_i18n.zh-CN = \"胡闹达学系列\""),
            "{rendered}"
        );
        // 自己输出来的块必须还能再读一遍，且再输出逐字节相同
        let again = parse_block(&rendered).expect("自己输出的块也要能读");
        assert_eq!(render_parsed(&again), rendered);
    }

    #[test]
    fn print_requires_kind_and_rejects_separate_bounds_in_both_scopes() {
        for scope in [
            "[[relations.default.rules]]",
            "[[relations.by_version]]\nversion = '>=1'\n[[relations.by_version.rules]]",
        ] {
            for rule in [
                "guid = 'a.b'",
                "kind = 'requires'\nguid = 'a.b'\nmin_version = '1'",
                "kind = 'compatible'\nguid = 'a.b'\nversion = '<2'\nmax_version = '1'",
                "kind = 'conflicts'\nguid = 'a.b'\nversion = '~=1.0'",
            ] {
                let note = format!("<!-- oc2-map\nlevel_set_name = 'X'\n{scope}\n{rule}\n-->");
                assert!(parse_block(&note).is_err(), "{note}");
            }
        }
    }

    /// 坏块要在回读阶段就报出来，而不是发出去等管理器解析失败。
    #[test]
    fn print_rejects_broken_blocks() {
        assert!(parse_block("没有块").is_err());
        assert!(parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\n").is_err());
        assert!(
            parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\nmin_version = \">=1.0\"\n-->\n")
                .is_err()
        );
        assert!(
            parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\n[[releases]]\nversion = \">=1.0\"\n-->\n")
                .is_err()
        );
        assert!(
            parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\nrequires = { \"a.b\" = \"~=1.0\" }\n-->\n")
                .is_err()
        );
    }

    #[test]
    fn print_rejects_legacy_fields_and_inline_rules() {
        for input in [
            "latest_mapset_version = 1",
            "latest_info_version = 1",
            "latest_version = '1'",
            "requires = { 'a.b' = '>=1' }",
            "compatible = { 'a.b' = '>=1' }",
            "conflicts = { 'a.b' = '<1' }",
            "[[file_conflicts]]\nfilename = 'old'\nfilepath = 'BepInEx/plugins/old'",
            "[[map_relations.default.rules]]\nkind = 'requires'\nguid = 'a.b'",
            "[[mod_relations.default.rules]]\nkind = 'requires'\nguid = 'a.b'",
            "[[release_relations]]\nversion = '>=1'\n[[release_relations.relations]]\nkind = 'requires'\nguid = 'a.b'",
            "[[relations]]\nkind = 'requires'\nguid = 'a.b'",
            "relations = [{ kind = 'requires', guid = 'a.b' }]",
            "relations.default.rules = [{ kind = 'requires', guid = 'a.b' }]",
            "relations.default.rules = []",
            "[[relations.by_version]]\nversion = '>=1'",
        ] {
            let note = format!("<!-- oc2-map\nlevel_set_name = 'X'\n{input}\n-->");
            assert!(parse_block(&note).is_err(), "{input}");
        }
    }

    #[test]
    fn info_alone_never_invents_a_package() {
        let note = "<!-- oc2-map\nlevel_set_name = 'X'\n-->";
        let block = render_block(&metadata(), &declarations()).unwrap();
        assert_eq!(
            field(&block_fields(&block), "latest_info_version"),
            r#""0.3.1""#
        );
        assert!(!block.contains("latest_mapset_version"));
        assert!(!block.contains("asset_versions"));
        let printed = render_parsed(&parse_block(note).unwrap());
        assert!(!printed.contains("latest_"));
        assert!(!printed.contains("asset_versions"));
    }

    #[test]
    fn print_keeps_author_order_and_incomplete_last_row() {
        let note = r#"<!-- oc2-map
level_set_name = "X"
asset_versions = [{ mapset_version = "5", info_version = "4" }, { mapset_version = "1" }]
-->"#;
        let rendered = render_parsed(&parse_block(note).unwrap());
        assert!(!rendered.contains("latest_"));
        assert_eq!(
            field(&block_fields(&rendered), "asset_versions"),
            r#"[{ mapset_version = "5", info_version = "4" }, { mapset_version = "1" }]"#
        );
        assert_eq!(render_parsed(&parse_block(&rendered).unwrap()), rendered);
    }

    #[test]
    fn print_round_trips_scoped_rules_and_file_conflicts_without_default() {
        let note = r#"<!-- oc2-map
level_set_name = "GAODA"

[[relations.by_version]]
version = ">=1"

[[relations.by_version.rules]]
kind = "requires"
mapid = "community.base"

[[relations.by_version.file_conflicts]]
filename = "old.json"
filepath = "BepInEx/plugins/Legacy/old.json"
hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
-->
"#;
        assert_eq!(render_parsed(&parse_block(note).unwrap()), note);
    }

    #[test]
    fn mixed_relation_tables_round_trip() {
        let note = r#"<!-- oc2-map
level_set_name = "X"

[[relations.default.rules]]
kind = "requires"
guid = "example.base"
version = ">=1.0"

[[relations.default.rules]]
kind = "requires"
mapid = " GAODA | GAODA | 胡闹达学 "

[[relations.default.rules]]
kind = "requires"
filename = "music.bundle"

[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = ['BepInEx\plugins', "BepInEx/plugins/Legacy"]

[[relations.default.rules]]
kind = "conflicts"
mapid = "author|map%7cname|"
version = "<2.0"
location = "BepInEx/plugins/Legacy/levels"

[[relations.default.rules]]
kind = "compatible"
mapid = "author|Map 100%25|"
version = "=2.0"


[[relations.default.rules]]
kind = "requires"
filename = "music.bundle"
optional = true
location = ["BepInEx/plugins/Music"]

[[relations.default.rules]]
kind = "conflicts"
mapid = "|other map|"
-->
"#;
        let rendered = render_parsed(&parse_block(note).unwrap());
        for expected in [
            r#"kind = "requires"
guid = "example.base"
version = ">=1.0""#,
            r#"kind = "requires"
mapid = "GAODA | GAODA | 胡闹达学""#,
            r#"kind = "requires"
filename = "music.bundle"
location = ["BepInEx/plugins"]"#,
            r#"kind = "conflicts"
filename = "old.dll"
location = ["BepInEx/plugins", "BepInEx/plugins/Legacy"]"#,
            r#"kind = "conflicts"
mapid = "author|map%7cname|"
version = "<2.0"
location = ["BepInEx/plugins/Legacy/levels"]"#,
            r#"kind = "compatible"
mapid = "author|Map 100%25|"
version = "==2.0""#,
            r#"kind = "requires"
filename = "music.bundle"
optional = true
location = ["BepInEx/plugins/Music"]"#,
            r#"kind = "conflicts"
mapid = "|other map|""#,
        ] {
            assert!(rendered.contains(expected), "{expected}\n{rendered}");
        }
        assert_eq!(render_parsed(&parse_block(&rendered).unwrap()), rendered);
    }

    #[test]
    fn print_preserves_distinct_rules_for_the_same_target() {
        let note = r#"<!-- oc2-map
level_set_name = "X"


[[relations.default.rules]]
kind = "conflicts"
guid = "Example.DLL"
prerelease = false

[[relations.default.rules]]
kind = "conflicts"
guid = "example.dll"
prerelease = true
location = "BepInEx/plugins/Legacy"

[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = "BepInEx/plugins/One"

[[relations.default.rules]]
kind = "conflicts"
filename = "old.dll"
location = "BepInEx/plugins/Two"
-->
"#;
        let rendered = render_parsed(&parse_block(note).unwrap());
        let parsed = parse_block(&rendered).unwrap();
        assert_eq!(parsed.relations.rows.len(), 4);
        assert_eq!(render_parsed(&parsed), rendered);
        assert!(rendered.contains(
            r#"guid = "Example.DLL"
prerelease = false"#
        ));
        assert!(rendered.contains(
            r#"guid = "example.dll"
prerelease = true"#
        ));
    }

    #[test]
    fn malformed_unified_rows_are_rejected() {
        for (row, expected) in [
            (
                r#"{"kind":"requires","guid":"example.base","mapid":"author|map|"}"#,
                "只能指定",
            ),
            (r#"{"kind":"requires","map_id":"author|map|"}"#, "只能指定"),
            (r#"{"kind":"requires","mapid":"  "}"#, "mapid"),
            (
                r#"{"kind":"requires","guid":"example.base","location":"BepInEx/plugins"}"#,
                "目录范围",
            ),
            (
                r#"{"kind":"conflicts","mapid":"author|map|","location":[]}"#,
                "不能为空数组",
            ),
            (
                r#"{"kind":"requires","filename":"music.bundle","location":["BepInEx/plugins/../Legacy"]}"#,
                "相对路径",
            ),
            (
                r#"{"kind":"requires","filename":"music.bundle","location":"BepInEx/patchers"}"#,
                "BepInEx/plugins",
            ),
            (
                r#"{"kind":"conflicts","filename":"old.dll","location":"BepInEx/plugins/Maps/levels/Set"}"#,
                "地图目录",
            ),
            (
                r#"{"kind":"conflicts","filename":"old.dll","location":[]}"#,
                "不能为空数组",
            ),
            (
                r#"{"kind":"requires","filename":"folder/music.bundle"}"#,
                "单个文件名",
            ),
            (r#"{"kind":"conflicts","filename":"*.dll"}"#, "通配符"),
            (
                r#"{"kind":"compatible","filename":"old.dll"}"#,
                "requires / conflicts",
            ),
            (
                r#"{"kind":"conflicts","filename":"old.dll","version":"*"}"#,
                "不能带版本",
            ),
            (
                r#"{"kind":"conflicts","filename":"old.dll","version":""}"#,
                "不能带版本",
            ),
            (
                r#"{"kind":"conflicts","filename":"old.dll","min_version":""}"#,
                "不能带版本",
            ),
            (
                r#"{"kind":"requires","filename":"music.bundle","prerelease":false}"#,
                "预发布",
            ),
        ] {
            let value = serde_json::from_str(&format!("[{row}]")).unwrap();
            let error = relations_wire::parse_rows(RELATIONS_ENV, value).unwrap_err();
            assert!(error.contains(expected), "{row}: {error}");
        }
    }

    #[test]
    fn map_id_is_explicit_and_independent_of_info_identity() {
        let mut decl = declarations();
        assert!(!render_block(&metadata(), &decl).unwrap().contains("mapid"));
        decl.mapid = Some("Community.Example".into());
        let block = render_block(&metadata(), &decl).unwrap();
        assert_eq!(
            field(&block_fields(&block), "mapid"),
            r#""Community.Example""#
        );
        assert_eq!(render_parsed(&parse_block(&block).unwrap()), block);
    }

    #[test]
    fn generated_asset_versions_and_default_rule_round_trip() {
        let mut declarations = declarations();
        declarations.latest_mapset_version = Some("0.3.2".into());
        declarations.asset = Some("daxue_v${version}.zip".to_string());
        declarations
            .asset_versions
            .push(asset_version("0.3.2", "0.3.1"));
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        let block = render_block(&metadata(), &declarations).unwrap();
        assert!(block.contains("[[relations.default.rules]]"));
        assert!(block.contains("asset_versions"));
        let new = parse_block(&block).expect("新声明应可回读");
        assert_eq!(render_parsed(&new), block);
    }
}

#[cfg(test)]
impl Declarations {
    /// 测试专用：`apply` 需要 `Overrides`，这里只改一个展示名。
    fn set_name_for_test(&mut self, locale: &'static str, value: &str) {
        match self.names.iter_mut().find(|(key, _)| *key == locale) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.names.push((locale, value.to_string())),
        }
    }

    fn set_group_for_test(&mut self, locale: &'static str, value: &str) {
        match self.groups.iter_mut().find(|(key, _)| *key == locale) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.groups.push((locale, value.to_string())),
        }
    }

    fn set_note_for_test(&mut self, locale: &'static str, value: &str) {
        match self.notes.iter_mut().find(|(key, _)| *key == locale) {
            Some(slot) => slot.1 = value.to_string(),
            None => self.notes.push((locale, value.to_string())),
        }
    }
}
