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
//! 3. **asset / latest_mapset_version / 关系** —— info 里根本没有（资产名是发布
//!    时定的，依赖是打包要求），只能由 CI 或作者给；地图包版本在块里叫
//!    `latest_mapset_version`，旧名 `latest_version` 只用于读已发布的 note；
//! 4. **`latest_info_version`** —— info 里自报的版本号，读完文件顺手写进来：
//!    作者不用给参数、也抄不错。`latest_mapset_version` 是作者显式定义的地图包版本，两者
//!    平时一起升；包升了而 info 忘改时，管理器据 `latest_info_version` 认出
//!    「装的已经是这个 Release 的 info」，不会一直催更新。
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
//! 声明块用 `relations` 数组，每行通过 `kind` 与 `guid` / `map_id` / `filename` 表明关系。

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

#[path = "../../../src-tauri/src/map_identity.rs"]
mod map_identity;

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

use std::collections::{BTreeMap, HashSet};
use std::process::ExitCode;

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
  oc2-info --convert <文件或文件夹>        只转换 LZMA Bundle，忽略其他操作

读取 info 时必填（--convert / --print 模式不需要）：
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
  不给就不写，管理器在卡片上显示「此地图暂无说明」。

发布信息（info 里没有，必须由作者给）：
  --asset <模板>       资产名模板，必须含 ${version} 占位符
                       例：--asset "daxue_v${version}.zip"
                       不给则不写 asset 行（管理器退回源文档条目的 asset_rules）
  --latest <版本>      作者指定的地图包版本号
                       不给则不写，管理器按版本号数字段取最大
  --latest 定义的是地图包版本，块里写成 latest_mapset_version（旧名 latest_version
  继续能读，重排后输出新名）；块里总会写 latest_info_version（info 自报的版本，
  不需要参数）。两者平时相同；不同时（包升了、info 忘改）管理器用
  latest_info_version 判「装的就是最新版」，不再一直催更新。

关系参数可以重复。地图 ID 和版本区间务必加引号。
  --requires   <GUID 或地图 ID> [区间]         必须存在且版本符合要求
  --compatible <GUID 或地图 ID> [区间]         已安装时版本必须符合要求
  --conflicts  <GUID 或地图 ID> [区间 [目录...]]  已安装且版本命中时冲突
  --requires   filename:<文件名> [目录...] [--hash SHA-256]  依赖指定文件
  --conflicts  filename:<文件名> [目录...] [--hash SHA-256]  与指定文件冲突

  地图 ID 来自目标地图 info 的 --json 输出（map_id），格式为 作者|英文集名|中文集名。
  --conflicts "gaoda|gaoda|胡闹达学" ">=0.3.0,<0.4.0"
  --conflicts com.example.oldloader "*" "BepInEx/plugins/Legacy"
  --conflicts filename:common-old "BepInEx/plugins/Legacy"

  省略区间表示任意版本。只限定冲突目录时，用 "*" 占据区间位置。
  目录为游戏相对路径，只匹配直接父目录。文件目标省略目录时检查 BepInEx/plugins 本层。
  上述关系输出到同一个 relations 数组，地图目标写作 map_id。

  --relations-for "<区间>"     后续关系归入该覆盖组，直到下一个 --relations-for。
                               命中时整组替换顶层关系。每组至少一条关系，区间须有限定。

  区间写法（version 表达式，逗号 = 同时满足，参数务必加引号）：
    >=1.0          只有下限（含）        >1.0    只有下限（不含）
    <=2.0          只有上限（含）        <2.0    只有上限（不含）
    >=1.0,<2.0     上下限都要（推荐）
    ==1.2.3        精确等于（=1.2.3 也接受）
    !=1.2.3        排除这个版本
    *              不限制版本（conflicts 里表示「只要装了就不行」）
  不支持 `~=`：兼容某一段请写成明确的上下限，例如 >=1.0,<2.0

  高级字段（prerelease / optional）命令行不提供，走环境变量的 JSON 写法，
  见 README「关系」一节。

其它：
  --convert <路径>     独立转换模式，优先于所有其他参数与 OC2_MAP_* 环境变量；
                       文件只处理自身，文件夹递归检查全部文件（不跟随链接）；
                       按内容识别 UnityFS，LZMA 转为 LZ4HC3 并安全替换源文件，
                       跳过非 Bundle、LZ4、LZ4HC 与未压缩文件；不再读取 info
                       或输出 JSON / 声明块。进度和汇总写 stderr，失败退出 1
  --json               输出地图身份（含可用于关系的 map_id）、关卡、路径与外部引用（一行 JSON）
  --print <note 文件>  回读模式：解析文件里的 <!-- oc2-map --> 块（含旧 [conflicts]、
                       file_conflicts 与 [[release_relations]]）并按统一格式重新输出；
                       只读文件、不修改。与 --info / --json 互斥
  --help, -h           显示这段说明

环境变量（CI 用；与命令行同名项时以命令行为准）：
  OC2_MAP_NAME_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA   展示名
  OC2_MAP_GROUP_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA  分组名（缺省 = 作者名）
  OC2_MAP_NOTE / OC2_MAP_NOTE_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA
     卡片说明（单语言与五语，可选）
  OC2_MAP_ASSET                                        资产名模板（含 ${version}）
  OC2_MAP_LATEST_VERSION                               最新版本号
  OC2_MAP_REQUIRES / OC2_MAP_COMPATIBLE / OC2_MAP_CONFLICTS
      JSON 对象，例如 {"dev.gua.overcooked.diylevel":">=0.10.0,<0.12.0"}
      对象值支持 version / prerelease / optional / location。旧 min_version 和 max_version 折成 version。
      OC2_MAP_CONFLICTS 也接受 {"common-old":{"filepath":"BepInEx/plugins/Legacy/common-old"}}。
  OC2_MAP_RELATIONS
      统一关系 JSON 数组，每项填写 kind，并从 guid、map_id、filename 中选择一个目标字段。
      例：[{"kind":"requires","map_id":"gaoda|gaoda|胡闹达学","version":">=0.3.1"},
           {"kind":"conflicts","filename":"old.dll","location":["BepInEx/plugins/Legacy"]}]
      GUID 与地图 ID 可省略 version。目录范围用于 conflicts 和 requires + filename。
      location 可写单个目录或目录数组，只匹配直接父目录。filename 支持 DLL 等精确文件名，
      只用于 requires / conflicts，不接受版本和预发布条件。可选目录限 BepInEx/plugins
      及其子目录（地图目录除外），省略时只检查 BepInEx/plugins 的直接文件。
      filename 可加 hash（64 位十六进制 SHA-256），只匹配指定目录内内容相同的同名文件。
      关系输入也接受 mapid 字段名。输出中的 location 统一为数组。
  OC2_MAP_RELEASE_RELATIONS
      按版本覆盖的关系组，JSON 数组（或单个对象），每项形如
      {"version":">=0.4.0","relations":[{"kind":"requires","filename":"music.bundle"}]}
      每组也接受旧关系对象；环境变量的组排在命令行组之前，两组 version 不许重复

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

/// 按版本覆盖的关系组（JSON 数组或单个对象）。CI 里一张包可能按版本换依赖，
/// 与 `[[release_relations]]` 同构；命令行用 `--relations-for` 表达同一件事。
const RELEASE_RELATIONS_ENV: &str = "OC2_MAP_RELEASE_RELATIONS";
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

/// 旧 CLI、环境变量和关系表使用的值。渲染时转换为统一条目。
#[derive(Debug, Clone, PartialEq, Eq)]
enum RelationValue {
    /// version 表达式原文：`>=1.0` / `<=2.0` / `>=1.0,<2.0` / `==1.2.3` / `*`。
    Range(String),
    /// 带高级字段的写法；命令行表达不了，只能从环境变量 JSON 或回读块来。
    Detailed(RelationDetails),
    /// 普通文件冲突；仅允许出现在 conflicts 表中。
    FileConflict {
        filepath: String,
        hash: Option<String>,
    },
}

/// 与应用侧 `RepositoryRelation` 的字段同名，方便对照源文档。
///
/// `version` 是 version 表达式（`>=1.0,<2.0`），空串表示不限版本。旧的两端写法
/// （`min_version` / `max_version`）只在环境变量的 JSON 与手写块里继续接受，读进来
/// 就折成 `version`，输出永远只有新形态 —— 块里同时留两种写法会让解析方两套都维护。
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RelationDetails {
    version: String,
    prerelease: Option<bool>,
    location: Option<Vec<String>>,
    optional: bool,
}

/// 按名索引的旧声明和统一关系条目在输出时合并。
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

/// 从命令行读到的「覆盖项」。
///
/// 先收集、再叠加到环境变量那份上：`--json` 模式完全不碰环境变量，所以不能
/// 一边解析参数一边读环境。
#[derive(Default)]
struct Overrides {
    names: Vec<(&'static str, String)>,
    groups: Vec<(&'static str, String)>,
    notes: Vec<(&'static str, String)>,
    note: Option<String>,
    asset: Option<String>,
    latest_version: Option<String>,
    relations: Relations,
    /// 按版本覆盖的关系组（`--relations-for`，按出现顺序）。
    release_relations: Vec<ReleaseRelations>,
}

#[path = "../../../src-tauri/src/file_relation_hash.rs"]
mod file_relation_hash;
mod paths;
mod relations_wire;

fn main() -> ExitCode {
    let arguments: Vec<_> = std::env::args_os().skip(1).collect();
    match convert::target(&arguments) {
        Ok(Some(path)) => return convert::run(path),
        Err(message) => return usage_error(message),
        Ok(None) => {}
    }
    let mut info_path: Option<String> = None;
    let mut print_path: Option<String> = None;
    let mut json_only = false;
    let mut overrides = Overrides::default();
    // 当前 `--relations-for` 组的下标；`None` = 还没出现，关系仍写顶层表。
    let mut current_relations_for: Option<usize> = None;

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
                let Some(value) = arguments.next() else {
                    return usage_error("--latest 后面缺少版本号");
                };
                overrides.latest_version = Some(value);
            }
            "--relations-for" => {
                let Some(spec) = arguments.next_if(|next| !next.starts_with("--") && next != "-h")
                else {
                    return usage_error(
                        "--relations-for 后面缺少版本区间（写成 >=0.4.0，并加引号）",
                    );
                };
                let version = match canonical_group_version(&spec) {
                    Ok(version) => version,
                    Err(message) => return content_error(&message),
                };
                overrides.release_relations.push(ReleaseRelations {
                    version,
                    relations: Relations::default(),
                });
                current_relations_for = Some(overrides.release_relations.len() - 1);
            }
            "--requires" | "--compatible" | "--conflicts" => {
                let kind = match argument.as_str() {
                    "--requires" => RelationKind::Requires,
                    "--compatible" => RelationKind::Compatible,
                    _ => RelationKind::Conflicts,
                };
                let operand = |next: &String| !next.starts_with("--") && next != "-h";
                let Some(target) = arguments.next_if(|next| operand(next) || next.contains('|'))
                else {
                    return usage_error(&format!("{argument} 后面缺少关系目标"));
                };
                let mut values = Vec::new();
                while let Some(value) = arguments.next_if(operand) {
                    values.push(value);
                }
                let hash = if arguments.next_if(|next| next == "--hash").is_some() {
                    let Some(hash) = arguments.next_if(operand) else {
                        return usage_error("--hash 后面缺少 SHA-256");
                    };
                    Some(hash)
                } else {
                    None
                };
                let relations = match current_relations_for {
                    None => &mut overrides.relations,
                    Some(index) => &mut overrides.release_relations[index].relations,
                };
                if let Err(message) = relations.insert_cli(kind, &target, values, hash) {
                    return content_error(&message);
                }
            }
            other => return usage_error(&format!("未知参数：{other}")),
        }
    }
    // `--print` 只回读已有块、不生成：这条冲突要先判，否则「空覆盖组」的报错会抢在
    // 前面，回读模式下的用户会看到一条让他去补关系项的提示。
    if let Some(path) = print_path {
        if !overrides.release_relations.is_empty() {
            return usage_error(
                "--print 与 --relations-for 不能同时使用（回读只校验已有块，不生成）",
            );
        }
        if info_path.is_some() || json_only {
            return usage_error("--print 与 --info / --json 不能同时使用");
        }
        return print_block(&path);
    }
    if let Some(version) = first_empty_group(&overrides.release_relations) {
        return usage_error(&format!(
            "--relations-for \"{version}\" 之后没有任何关系项（requires / compatible / conflicts 至少给一条）"
        ));
    }
    let Some(path) = info_path else {
        return usage_error("缺少参数：--info <info 文件路径>");
    };
    run(&path, json_only, overrides)
}

/// 读文件 → 解析 → 输出。
fn run(path: &str, json_only: bool, overrides: Overrides) -> ExitCode {
    let entries = match asset_bundle::read_bundle_metadata_file(std::path::Path::new(path)) {
        Ok(entries) => entries,
        Err(error) => {
            eprintln!("解析失败：{path}：{}", describe(&error));
            return ExitCode::from(1);
        }
    };
    let mut documents = asset_bundle::metadata_documents(entries);
    if json_only {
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
        return print_json(&metadata, resources, path);
    }
    let Some(metadata) = documents.find_map(|(_, file)| asset_bundle::collect_level_set(&file))
    else {
        return content_error(&describe(&asset_bundle::ParseError::MissingLevelSetInfo));
    };
    let mut declarations = match Declarations::from_env() {
        Ok(declarations) => declarations,
        Err(message) => return content_error(&message),
    };
    if let Err(message) = declarations.apply(overrides) {
        return content_error(&message);
    }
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
    note: Option<String>,
    asset: Option<String>,
    latest_version: Option<String>,
    relations: Relations,
    /// 按版本覆盖的关系组：环境变量的在前、命令行的按出现顺序在后。
    release_relations: Vec<ReleaseRelations>,
}

impl Declarations {
    fn from_env() -> Result<Self, String> {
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
        let mut relations = Relations::default();
        for kind in RelationKind::ALL {
            read_env_relations(&mut relations, kind)?;
        }
        if let Some(raw) = env_value(RELATIONS_ENV) {
            let rows = serde_json::from_str(&raw)
                .map_err(|error| format!("{RELATIONS_ENV} 不是合法 JSON：{error}"))?;
            relations.rows = relations_wire::parse_rows(RELATIONS_ENV, rows)?;
        }
        let release_relations = release_relations_from_env()?;
        // 环境变量内部也要判重：两组区间相同，谁生效取决于顺序，写出来就是歧义
        ensure_unique_group_versions(&release_relations)?;
        Ok(Self {
            names,
            groups,
            notes,
            note: env_value("OC2_MAP_NOTE"),
            asset: env_value("OC2_MAP_ASSET"),
            latest_version: env_value("OC2_MAP_LATEST_VERSION"),
            relations,
            release_relations,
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
        if let Some(note) = overrides.note {
            self.note = Some(note);
        }
        if let Some(asset) = overrides.asset {
            self.asset = Some(asset);
        }
        if let Some(latest) = overrides.latest_version {
            self.latest_version = Some(latest);
        }
        self.relations.merge_overrides(overrides.relations);
        /*
         * 覆盖组不合并、按序追加：先环境变量、再命令行。区间相同的两组谁覆盖
         * 谁取决于顺序，与其猜作者意图，不如判成配置错误。
         */
        let mut release_relations = std::mem::take(&mut self.release_relations);
        release_relations.extend(overrides.release_relations);
        ensure_unique_group_versions(&release_relations)?;
        self.release_relations = release_relations;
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

/// 读 `OC2_MAP_RELEASE_RELATIONS`；没写就是没有覆盖组。
fn release_relations_from_env() -> Result<Vec<ReleaseRelations>, String> {
    match env_value(RELEASE_RELATIONS_ENV) {
        Some(raw) => parse_release_relations(&raw),
        None => Ok(Vec::new()),
    }
}

/// 解析覆盖组的 JSON：数组或单个对象都收。
///
/// 顺序就是生效顺序（管理器按版本优先级挑一张），所以不排序、也不合并同名
/// 区间 —— 两组同区间谁生效取决于顺序，判成错误比猜作者意图安全。
fn parse_release_relations(raw: &str) -> Result<Vec<ReleaseRelations>, String> {
    let parsed: serde_json::Value = serde_json::from_str(raw)
        .map_err(|error| format!("{RELEASE_RELATIONS_ENV} 不是合法 JSON：{error}"))?;
    parse_release_relation_groups(RELEASE_RELATIONS_ENV, parsed)
}

fn parse_release_relation_groups(
    source: &str,
    parsed: serde_json::Value,
) -> Result<Vec<ReleaseRelations>, String> {
    let items = match parsed {
        serde_json::Value::Array(items) => items,
        object @ serde_json::Value::Object(_) => vec![object],
        _ => {
            return Err(format!(
                "{source} 必须是数组（单个对象也接受），每项形如 {{\"version\": \">=0.4.0\", \"requires\": {{\"GUID\": \">=0.12.0\"}}}}"
            ));
        }
    };
    let mut groups = Vec::new();
    for item in items {
        let serde_json::Value::Object(mut fields) = item else {
            return Err(format!(
                "{source} 里的每一项都必须是对象（带 version 与关系表）：{item}"
            ));
        };
        let mut read_version = |key| {
            fields
                .remove(key)
                .map(|value| json_text(&value, source, "覆盖组", key))
                .transpose()
        };
        let explicit = read_version("version")?.unwrap_or_default();
        let min = read_version("min_version")?.unwrap_or_default();
        let max = read_version("max_version")?.unwrap_or_default();
        let version = if explicit.is_empty() {
            fold_bounds(&min, &max)
        } else {
            explicit
        };
        let version =
            canonical_group_version(&version).map_err(|error| format!("{source}：{error}"))?;
        let group_source = format!("{source} 的 \"{version}\"");
        let mut relations = Relations::default();
        if let Some(rows) = fields.remove("relations") {
            relations.rows = relations_wire::parse_rows(&group_source, rows)?;
        }
        if let Some(files) = fields.remove("file_conflicts") {
            relations.file_conflicts = relations_wire::parse_file_conflicts(&group_source, files)?;
        }
        for (key, field) in fields {
            let kind =
                kind_from_key(&key).ok_or_else(|| format!("{group_source} 出现未知键 `{key}`"))?;
            let serde_json::Value::Object(object) = field else {
                return Err(format!("{group_source} 里的 {key} 必须是关系对象"));
            };
            for (target, value) in object {
                let relation = relation_from_json(&group_source, &target, &value)?;
                relations.insert(kind, &target, relation)?;
            }
        }
        if relations.is_empty() {
            return Err(format!("{source} 里的 \"{version}\" 没有任何关系项"));
        }
        groups.push(ReleaseRelations { version, relations });
    }
    Ok(groups)
}

/// 两个覆盖组的区间重复：谁生效取决于顺序，判成错误。
fn ensure_unique_group_versions(groups: &[ReleaseRelations]) -> Result<(), String> {
    let mut seen: HashSet<&str> = HashSet::new();
    for group in groups {
        if !seen.insert(group.version.as_str()) {
            return Err(format!(
                "按版本覆盖的区间写了两次：\"{}\"（环境变量与命令行合并后不许重复）",
                group.version
            ));
        }
    }
    Ok(())
}

/// 第一个一条关系都没有的覆盖组（`--relations-for` 写了却没给关系项）。
fn first_empty_group(groups: &[ReleaseRelations]) -> Option<&str> {
    groups
        .iter()
        .find(|group| group.relations.is_empty())
        .map(|group| group.version.as_str())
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
///
/// CI 里常出现 `env: { OC2_MAP_LATEST_VERSION: ${{ vars.X }} }` 而变量没配，
/// 于是值变成空串 —— 这种「定义了但没值」不该被当成「作者指定了空版本号」。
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

/// 校验并规范化一张覆盖表的版本区间。
///
/// 与关系值里的区间不同，`*` 与空必须拒绝：管理器的 `release_relation_overrides`
/// 会把「不限版本」的覆盖表整张丢掉（它等价于直接改顶层表），作者却以为限定了
/// 范围。拦在生成阶段，比发完 Release 才发现不生效好。
fn canonical_group_version(raw: &str) -> Result<String, String> {
    let text = raw.trim();
    if text.is_empty() {
        return Err("按版本覆盖的区间不能是空串；写成明确的区间，例如 >=0.4.0".to_string());
    }
    let range = VersionRange::parse(text).map_err(|message| spec_error(text, &message))?;
    if range.is_any() {
        return Err(format!(
            "按版本覆盖的区间不能是 `{text}`（等于不限版本，管理器会把这张覆盖表丢掉）；写成明确的区间，例如 >=0.4.0"
        ));
    }
    for clause in range.clauses() {
        check_version_token(&clause.version, text)?;
    }
    Ok(range.canonical())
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

/// 输出声明块。
///
/// `latest_info_version` 无条件写进块里（作者没给 `--latest` 时也写）：它是
/// 这份 info 自己报的版本，管理器据此判断「本地装的就是这个 Release 的 info」。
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
    if let Some(latest) = declarations.latest_version.as_deref()
        && latest != metadata.version
    {
        /*
         * 实测踩过：某个 tag 的资产名写 v0.3.2，info 里的版本号却是 0.3.1。
         * 两个号都来自作者、都对不上，装完就会一直显示「可更新」。这里只警告
         * 不失败：块本身是合法的，取哪个号是作者的判断。
         */
        eprintln!(
            "警告：info 里的版本号是 {}，--latest 是 {latest}；两者不一致时以资产名为准",
            metadata.version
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
        if let Some(note) = declarations.note_for(locale).map(str::trim)
            && !note.is_empty()
        {
            lines.push((format!("note_i18n.{locale}"), toml_string(note)));
        }
    }
    if let Some(asset) = declarations.asset.as_deref() {
        lines.push(("asset".to_string(), toml_string(asset)));
    }
    if let Some(latest) = declarations.latest_version.as_deref() {
        lines.push((MAPSET_VERSION_KEY.to_string(), toml_string(latest)));
    }
    // 无条件写：info 自报的版本与作者显式给的包版本是两回事，别拿一个顶另一个
    lines.push((
        "latest_info_version".to_string(),
        toml_string(metadata.version.trim()),
    ));
    lines.extend(declarations.relations.render());

    Ok(render_fields(&lines, &declarations.release_relations))
}

/// 声明块正文（对齐 + 开头），不含结尾的 `-->`。
///
/// 拆成「正文」与「结尾」两段，是因为 `[[release_relations]]` 这些表必须落在
/// 结尾标记之前：先拼正文、再追加表、最后补 `-->`，两条输出路径才不用各拼一遍。
fn render_block_body(lines: &[(String, String)]) -> String {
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
    block
}

/// 只有字段的块（生成路径）：正文 + 按版本覆盖表 + 结尾。
///
/// `[[release_relations]]` 必须落在块尾：TOML 的表头之后不能再回去写标量。
/// 空行把表和字段分开，与 `--print` 重排出来的形态逐字节一致（round-trip 守门）。
fn render_fields(lines: &[(String, String)], release_relations: &[ReleaseRelations]) -> String {
    let mut block = render_block_body(lines);
    for section in release_relations {
        block.push('\n');
        block.push_str("[[release_relations]]\n");
        block.push_str(&format!("version = {}\n", toml_string(&section.version)));
        for (key, value) in section.relations.render() {
            block.push_str(&format!("{key} = {value}\n"));
        }
    }
    block.push_str("-->\n");
    block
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
    /// `[[release_relations]]`：按版本区间整体替换关系表的覆盖项。
    release_relations: Vec<ReleaseRelations>,
}

/// 一条版本覆盖：这个版本区间内改用这套关系表。
///
/// 生成（`--relations-for` / `OC2_MAP_RELEASE_RELATIONS`）与回读（`--print`）
/// 共用同一个结构：两边写出来的块必须逐字节一致，否则作者拿生成结果与回读结果
/// diff 时会看到满屏假改动。
#[derive(Debug)]
struct ReleaseRelations {
    version: String,
    relations: Relations,
}

/// 块里地图包版本字段的名字（作者用 `--latest` / `OC2_MAP_LATEST_VERSION` 定义）。
const MAPSET_VERSION_KEY: &str = "latest_mapset_version";

/// 旧名：已发布的 Release note 里写的是它，回读时接受、重排时改写成新名。
const LEGACY_MAPSET_VERSION_KEY: &str = "latest_version";

/// 块里允许出现的标量字段。
fn is_block_string_key(key: &str) -> bool {
    matches!(
        key,
        "level_set_name"
            | "level_set_name_zh"
            | "author"
            | "note"
            | "asset"
            | MAPSET_VERSION_KEY
            | LEGACY_MAPSET_VERSION_KEY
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
        release_relations: Vec::new(),
    };
    let table: toml::Table = toml::from_str(body).map_err(|error| error.to_string())?;
    if table
        .get("level_set_name")
        .and_then(toml::Value::as_str)
        .is_none_or(|name| name.trim().is_empty())
    {
        return Err("oc2-map 块缺少 level_set_name".to_string());
    }
    for (key, value) in table {
        if let Some(kind) = kind_from_key(&key) {
            let table = value
                .as_table()
                .ok_or_else(|| format!("{key} 必须是关系表"))?;
            for (target, value) in table {
                let value = serde_json::to_value(value).map_err(|error| error.to_string())?;
                let relation = relation_from_json(&key, target, &value)?;
                block.relations.insert(kind, target, relation)?;
            }
        } else if key == "relations" {
            let rows = serde_json::to_value(value).map_err(|error| error.to_string())?;
            block.relations.rows = relations_wire::parse_rows(&key, rows)?;
        } else if key == "file_conflicts" {
            let files = serde_json::to_value(value).map_err(|error| error.to_string())?;
            block.relations.file_conflicts =
                relations_wire::parse_file_conflicts("oc2-map", files)?;
        } else if key == "release_relations" {
            let value = serde_json::to_value(value).map_err(|error| error.to_string())?;
            if !value.is_array() {
                return Err("`release_relations` 必须写成数组表".to_string());
            }
            block.release_relations = parse_release_relation_groups("release_relations", value)?;
            ensure_unique_group_versions(&block.release_relations)?;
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
            let field = if key == LEGACY_MAPSET_VERSION_KEY {
                MAPSET_VERSION_KEY.to_owned()
            } else {
                key
            };
            if block.fields.iter().any(|(existing, _)| existing == &field) {
                return Err(format!("字段 `{field}` 写了两次"));
            }
            block.fields.push((field, value));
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
    Ok(block)
}

fn render_field_value(value: &toml::Value) -> String {
    match value {
        toml::Value::String(text) => toml_string(text),
        toml::Value::Array(rows) => {
            let rows = rows
                .iter()
                .map(render_field_value)
                .collect::<Vec<_>>()
                .join(", ");
            format!("[{rows}]")
        }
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
    let mut lines: Vec<(String, String)> = block
        .fields
        .iter()
        .map(|(key, value)| (key.clone(), render_field_value(value)))
        .collect();
    lines.extend(block.relations.render());
    render_fields(&lines, &block.release_relations)
}

/// JSON facts retain original identity keys and add metadata/resource declarations.
fn print_json(
    metadata: &LevelSetMetadata,
    resources: paths::ResourcePaths,
    path: &str,
) -> ExitCode {
    let mut payload = match serde_json::to_value(metadata) {
        Ok(value) => value,
        Err(error) => return content_error(&error.to_string()),
    };
    let object = payload.as_object_mut().unwrap();
    object.insert(
        "map_id".into(),
        serde_json::json!(relations_wire::map_id(metadata)),
    );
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
            note: None,
            asset: None,
            latest_version: None,
            relations: Relations::default(),
            release_relations: Vec::new(),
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
        let fields = block_fields(&block);
        assert_eq!(
            field(&fields, "relations"),
            r#"[{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0" }, { kind = "compatible", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0,<=0.11.9" }, { kind = "conflicts", guid = "com.ch3ngyz.plugin.HostUtilities", version = "*" }]"#
        );
    }

    /// 高级写法：`prerelease` 与 `optional` 原样落进内联表，布尔不带引号。
    #[test]
    fn detailed_relation_values_render_inline_table() {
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
        let fields = block_fields(&block);
        assert_eq!(
            field(&fields, "relations"),
            r#"[{ kind = "requires", guid = "com.bepis.bepinex.configurationmanager", optional = true }, { kind = "conflicts", guid = "com.ch3ngyz.plugin.HostUtilities", prerelease = true }]"#
        );
    }

    #[test]
    fn empty_legacy_details_render_as_unversioned_row() {
        let note = "<!-- oc2-map\nlevel_set_name = \"X\"\nrequires = { \"a.b\" = {} }\n-->\n";
        let rendered = render_parsed(&parse_block(note).unwrap());
        assert_eq!(
            field(&block_fields(&rendered), "relations"),
            r#"[{ kind = "requires", guid = "a.b" }]"#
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
        declarations.latest_version = Some("0.3.2".to_string());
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
                    "relations",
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
        let note = include_str!("../../../src-tauri/resources/examples/map-release-note.md");
        let parsed = parse_block(note).expect("管理器示例声明应可回读");
        let files = parsed.relations.get(RelationKind::Conflicts);
        assert!(matches!(
            files.get("common-legacy"),
            Some(RelationValue::FileConflict { filepath, hash: Some(hash) })
                if filepath == "BepInEx/plugins/Legacy/common-legacy"
                    && hash.len() == 64
        ));
        let rendered = render_parsed(&parsed);
        assert!(rendered.contains(
            r#"guid = "com.example.legacyloader", version = "<2.0", location = ["BepInEx/plugins/Legacy"]"#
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
            rendered.contains("\"common-legacy\" = { filepath ="),
            "{rendered}"
        );
        let again = parse_block(&rendered).expect("重排后的管理器格式应可再次读取");
        assert_eq!(render_parsed(&again), rendered);

        let releases = parse_release_relations(
            r#"{"version":">=2.0.0","conflicts":{"com.example.oldloader":{"location":"BepInEx/plugins/Legacy"},"common-old":{"filepath":"BepInEx/plugins/Legacy/common-old"}}}"#,
        )
        .expect("覆盖组应可同时声明 GUID 和文件冲突");
        let mut declarations = declarations();
        declarations.release_relations = releases;
        let generated = render_fields(
            &[
                ("level_set_name".to_owned(), toml_string("x")),
                ("author".to_owned(), toml_string("y")),
            ],
            &declarations.release_relations,
        );
        assert!(generated.contains(
            r#"{ kind = "conflicts", filename = "common-old", location = ["BepInEx/plugins/Legacy"] }"#
        ));
        assert!(generated.contains(
            r#"{ kind = "conflicts", guid = "com.example.oldloader", location = ["BepInEx/plugins/Legacy"] }"#
        ));
        assert!(!generated.contains("filepath"));
        let parsed = parse_block(&generated).expect("生成的逐版本文件冲突应可回读");
        assert_eq!(render_parsed(&parsed), generated);
    }

    #[test]
    fn print_preserves_manager_file_conflict_arrays_and_only_projects_equivalent_rows() {
        let hash = "AB".repeat(32);
        let note = format!(
            r#"<!-- oc2-map
level_set_name = "X"
conflicts = {{ "file?.json" = {{ filepath = "BepInEx/plugins/file?.json" }} }}
file_conflicts = [
  {{ filename = "plain.json", filepath = "BepInEx/plugins/plain.json" }},
  {{ filename = "moved.json", filepath = "BepInEx/plugins/One/layout.json", hash = "{hash}" }},
  {{ filename = "moved.json", filepath = "BepInEx/plugins/Two/layout.json", hash = "{hash}" }},
]

[[release_relations]]
version = ">=2"
file_conflicts = [{{ filename = "bundle", filepath = "BepInEx/plugins/bundle", hash = "{hash}" }}]
-->
"#
        );
        let rendered = render_parsed(&parse_block(&note).unwrap());
        assert!(rendered.contains(
            r#"{ kind = "conflicts", filename = "plain.json", location = ["BepInEx/plugins"] }"#
        ));
        assert!(rendered.contains(r#""file?.json" = { filepath = "BepInEx/plugins/file?.json" }"#));
        assert_eq!(rendered.matches(&hash).count(), 3);
        let parsed = parse_block(&rendered).unwrap();
        assert_eq!(parsed.relations.file_conflicts.len(), 2);
        assert_eq!(
            parsed.release_relations[0].relations.file_conflicts.len(),
            1
        );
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

    /// 回读：`[[release_relations]]` 与对象形态的关系值都要能读出来并原样输出。
    #[test]
    fn print_round_trip_keeps_release_relations() {
        let note = r#"前置正文

<!-- oc2-map
level_set_name = "GAODA"
author         = "GAODA"
asset          = "gaoda_v${version}.zip"
latest_version = "0.3.1"
requires       = { "dev.gua.overcooked.diylevel" = ">=0.10.0,<0.12.0" }
conflicts      = { "com.ch3ngyz.plugin.HostUtilities" = { version = ">=4.0.0", prerelease = true } }

[[release_relations]]
version  = ">=0.4.0"
requires = { "dev.gua.overcooked.diylevel" = ">=0.12.0" }
-->

后置正文
"#;
        let parsed = parse_block(note).expect("块应当能解析");
        assert_eq!(parsed.release_relations.len(), 1);
        assert_eq!(parsed.release_relations[0].version, ">=0.4.0");
        let rendered = render_parsed(&parsed);
        assert!(rendered.starts_with("<!-- oc2-map\n"), "{rendered}");
        assert!(rendered.ends_with("-->\n"), "{rendered}");
        assert!(rendered.contains("[[release_relations]]"), "{rendered}");
        assert!(rendered.contains("version = \">=0.4.0\""), "{rendered}");
        assert!(
            rendered.contains(r#"relations = [{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.12.0" }]"#),
            "{rendered}"
        );
        // 自己输出来的块必须还能再读一遍，且再输出逐字节相同
        let again = parse_block(&rendered).expect("自己输出的块也要能读");
        assert_eq!(render_parsed(&again), rendered);
    }

    /// 回读：`group_i18n.*` 是已知字段，能读出来并原样重排（以前会报未知字段）。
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

    /// 手写块里的旧两端写法折成 version，输出不再出现 min_version。
    #[test]
    fn print_folds_legacy_min_max() {
        let note = "<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\nrequires = { \"a.b\" = { min_version = \"4.0.0\", max_version = \"4.9.0\" } }\n-->\n";
        let parsed = parse_block(note).unwrap();
        let rendered = render_parsed(&parsed);
        assert!(
            rendered.contains("version = \">=4.0.0,<=4.9.0\""),
            "{rendered}"
        );
        assert!(!rendered.contains("min_version"), "{rendered}");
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
            parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\n[[release_relations]]\nrequires = { \"a.b\" = \">=1.0\" }\n-->\n")
                .is_err()
        );
        assert!(
            parse_block("<!-- oc2-map\nlevel_set_name = \"X\"\nauthor = \"Y\"\nrequires = { \"a.b\" = \"~=1.0\" }\n-->\n")
                .is_err()
        );
    }

    /// 块里的 `latest_info_version` 就是 info 自报的版本号，且紧跟
    /// `latest_mapset_version`；作者没给 `--latest` 时照样写（自动字段，不受参数影响）。
    #[test]
    fn block_carries_latest_info_version() {
        let mut with_latest = declarations();
        with_latest.latest_version = Some("0.7".to_string());
        let block = render_block(&metadata(), &with_latest).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "latest_mapset_version"), "\"0.7\"");
        assert_eq!(field(&fields, "latest_info_version"), "\"0.3.1\"");
        let latest = fields
            .iter()
            .position(|(key, _)| key == "latest_mapset_version")
            .unwrap();
        let info = fields
            .iter()
            .position(|(key, _)| key == "latest_info_version")
            .unwrap();
        assert_eq!(info, latest + 1, "{block}");

        // 没有地图包版本：info 版本仍写，位置仍在三张关系表之前（块里最后一个标量）
        let block = render_block(&metadata(), &declarations()).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "latest_info_version"), "\"0.3.1\"");
        assert_eq!(
            fields.last().unwrap().0.as_str(),
            "latest_info_version",
            "{block}"
        );
    }

    /// 包版本与 info 版本不一致（包升了、info 忘改）时两行都在：管理器看的是
    /// `latest_info_version`，`latest_mapset_version` 只描述包，两者谁都不许顶替对方。
    #[test]
    fn package_version_and_info_version_are_independent() {
        let mut declarations = declarations();
        declarations.latest_version = Some("0.7".to_string());
        let block = render_block(&metadata(), &declarations).unwrap();
        let fields = block_fields(&block);
        assert_eq!(field(&fields, "latest_mapset_version"), "\"0.7\"");
        assert_eq!(field(&fields, "latest_info_version"), "\"0.3.1\"");
        assert_ne!(
            field(&fields, "latest_mapset_version"),
            field(&fields, "latest_info_version"),
            "{block}"
        );
    }

    /// 回读：`latest_info_version` 是已知字段，重排后逐字节稳定（以前会报未知字段）。
    #[test]
    fn print_round_trip_keeps_latest_info_version() {
        let note = "<!-- oc2-map\nlevel_set_name = \"GAODA\"\nauthor = \"GAODA\"\nlatest_mapset_version = \"0.7\"\nlatest_info_version = \"0.69\"\n-->\n";
        let parsed = parse_block(note).expect("latest_info_version 应当能回读");
        // 对齐宽度由最长键决定，所以按字段值断言，不写死中间的空白数
        assert!(
            parsed
                .fields
                .iter()
                .any(|(key, value)| key == "latest_info_version" && value.as_str() == Some("0.69")),
            "{note}"
        );
        let rendered = render_parsed(&parsed);
        assert!(rendered.contains("latest_info_version"), "{rendered}");
        let again = parse_block(&rendered).expect("自己输出的块也要能读");
        assert_eq!(render_parsed(&again), rendered);
    }

    /// 旧名 `latest_version` 只读不写：老 Release note 回读不报未知字段，重排后
    /// 统一写成 `latest_mapset_version`；两个名字同时出现算作者写重。
    #[test]
    fn print_accepts_legacy_latest_version_and_renames() {
        let note = "<!-- oc2-map\nlevel_set_name = \"GAODA\"\nlatest_version = \"0.7\"\n-->\n";
        let parsed = parse_block(note).expect("旧名 latest_version 应当能回读");
        assert!(
            parsed
                .fields
                .iter()
                .any(|(key, value)| key == "latest_mapset_version" && value.as_str() == Some("0.7")),
            "{note}"
        );
        let rendered = render_parsed(&parsed);
        assert!(rendered.contains("latest_mapset_version"), "{rendered}");
        assert!(!rendered.contains("latest_version = "), "{rendered}");
        // 幂等：重排出来的块再读一遍，逐字节相同
        let again = parse_block(&rendered).expect("重排后的块要能再读");
        assert_eq!(render_parsed(&again), rendered);

        assert!(
            parse_block(
                "<!-- oc2-map\nlevel_set_name = \"GAODA\"\nlatest_mapset_version = \"0.7\"\nlatest_version = \"0.7\"\n-->\n"
            )
            .is_err()
        );
    }

    /// 用旧版工具的实际输出验证既有声明块的迁移。
    const LEGACY_DAXUE_BLOCK: &str = concat!(
        r#"<!-- oc2-map
level_set_name        = "GAODA"
level_set_name_zh     = "胡闹达学"
author                = "GAODA"
name_i18n.zh-CN       = "胡闹达学"
name_i18n.en          = "GAODA"
group_i18n.zh-CN      = "GAODA"
group_i18n.en         = "GAODA"
asset                 = "daxue_v${version}.zip"
latest_mapset_version = "0.3.2"
latest_info_version   = "0.3.1"
requires              = { "dev.gua.overcooked.diylevel" = ">=0.10.0" }
-->"#,
        "\n"
    );

    fn group(version: &str, kind: RelationKind, guid: &str, spec: &str) -> ReleaseRelations {
        let mut relations = Relations::default();
        relations.insert(kind, guid, range(spec)).unwrap();
        ReleaseRelations {
            version: canonical_group_version(version).unwrap(),
            relations,
        }
    }

    /// 生成按版本覆盖组：顶层表不动，覆盖表落在块尾的 `[[release_relations]]` 里。
    #[test]
    fn relations_for_group_renders_at_block_tail() {
        let mut declarations = declarations();
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        declarations.release_relations.push(group(
            ">=0.4.0",
            RelationKind::Requires,
            "dev.gua.overcooked.diylevel",
            ">=0.12.0",
        ));

        let block = render_block(&metadata(), &declarations).unwrap();
        assert!(block.ends_with("-->\n"), "{block}");
        // 顶层表在覆盖表之前，两张表各写各的，没有互相污染
        let top = block.find(">=0.10.0").expect(&block);
        let section = block.find("[[release_relations]]").expect(&block);
        assert!(top < section, "{block}");

        let parsed = parse_block(&block).expect("生成的块要能被自己回读");
        assert_eq!(parsed.release_relations.len(), 1);
        assert_eq!(parsed.release_relations[0].version, ">=0.4.0");
        for (relations, version) in [
            (&parsed.relations, ">=0.10.0"),
            (&parsed.release_relations[0].relations, ">=0.12.0"),
        ] {
            assert_eq!(
                relations.render(),
                vec![(
                    "relations".into(),
                    format!(
                        r#"[{{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = "{version}" }}]"#
                    ),
                )]
            );
        }
    }

    /// 多个覆盖组按出现顺序输出，不排序、不合并。
    #[test]
    fn multiple_relations_for_groups_keep_order() {
        let mut declarations = declarations();
        declarations.release_relations.push(group(
            ">=0.6.0",
            RelationKind::Compatible,
            "dev.gua.overcooked.diylevel",
            ">=0.13.0",
        ));
        declarations.release_relations.push(group(
            ">=0.4.0",
            RelationKind::Requires,
            "dev.gua.overcooked.diylevel",
            ">=0.12.0",
        ));
        let block = render_block(&metadata(), &declarations).unwrap();
        let first = block.find("version = \">=0.6.0\"").expect(&block);
        let second = block.find("version = \">=0.4.0\"").expect(&block);
        assert!(first < second, "{block}");
    }

    /// `OC2_MAP_RELEASE_RELATIONS`：数组与单对象、字符串值与对象值都收。
    #[test]
    fn release_relations_json_accepts_array_and_object() {
        let groups = parse_release_relations(
            r#"[{"version":">=2.0.0","requires":{"dev.gua.overcooked.diylevel":">=0.20.0"}},{"version":">=3.0.0","conflicts":{"com.example.oldloader":{"version":">=4.0.0","prerelease":true}}}]"#,
        )
        .expect("数组应当能解析");
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].version, ">=2.0.0");
        assert_eq!(
            groups[0].relations.render(),
            vec![("relations".into(), r#"[{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.20.0" }]"#.into())]
        );
        assert_eq!(
            groups[1].relations.render(),
            vec![("relations".into(), r#"[{ kind = "conflicts", guid = "com.example.oldloader", version = ">=4.0.0", prerelease = true }]"#.into())]
        );

        // 只有一个组时可以省掉数组
        let single = parse_release_relations(r#"{"version":">=2.0.0","requires":{"a.b":">=1.0"}}"#)
            .expect("单对象应当能解析");
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].version, ">=2.0.0");
    }

    /// 环境变量的组排在命令行组之前；合并后区间重复判错。
    #[test]
    fn env_groups_precede_cli_groups_and_duplicates_are_rejected() {
        let mut declarations = declarations();
        declarations.release_relations =
            parse_release_relations(r#"[{"version":">=2.0.0","requires":{"a.b":">=1.0"}}]"#)
                .expect("环境变量组");
        let overrides = Overrides {
            release_relations: vec![group(">=3.0.0", RelationKind::Conflicts, "a.b", "*")],
            ..Default::default()
        };
        declarations.apply(overrides).expect("合并应当成功");
        assert_eq!(declarations.release_relations.len(), 2);
        assert_eq!(declarations.release_relations[0].version, ">=2.0.0");
        assert_eq!(declarations.release_relations[1].version, ">=3.0.0");

        let error = declarations
            .apply(Overrides {
                release_relations: vec![group(">=2.0.0", RelationKind::Conflicts, "a.b", "*")],
                ..Default::default()
            })
            .unwrap_err();
        assert!(error.contains(">=2.0.0"), "{error}");
        assert!(error.contains("两次"), "{error}");
    }

    /// 覆盖组的区间必须限定范围：空串、`*`、裸版本号、`~=` 都拒绝。
    #[test]
    fn relations_for_rejects_unbounded_and_bare_versions() {
        for raw in ["", "   ", "*", "0.4.0", "~=1.0"] {
            assert!(canonical_group_version(raw).is_err(), "应当拒绝：{raw:?}");
        }
        assert_eq!(canonical_group_version(" >=0.4.0 ").unwrap(), ">=0.4.0");
        assert_eq!(canonical_group_version("=1.2.3").unwrap(), "==1.2.3");
    }

    /// 写了 `--relations-for` 却一条关系都没给：报错并指出是哪个区间。
    #[test]
    fn relations_for_group_without_relations_is_rejected() {
        let empty = ReleaseRelations {
            version: ">=2.0.0".to_string(),
            relations: Relations::default(),
        };
        assert_eq!(first_empty_group(&[empty]), Some(">=2.0.0"));
        assert_eq!(
            first_empty_group(&[group(">=3.0.0", RelationKind::Requires, "a.b", ">=1.0")]),
            None
        );

        let error = parse_release_relations(r#"[{"version":">=2.0.0"}]"#).unwrap_err();
        assert!(error.contains(">=2.0.0"), "{error}");
        assert!(error.contains("没有任何关系项"), "{error}");
    }

    /// 坏 JSON 的各种形状都要报错，别静默生成一张空覆盖表。
    #[test]
    fn release_relations_json_rejects_broken_items() {
        for raw in [
            r#"[{"requires":{"a.b":">=1.0"}}]"#,
            r#"[{"version":"","requires":{"a.b":">=1.0"}}]"#,
            r#"[{"version":">=2.0.0","unknown":{}}]"#,
            r#"[{"version":">=2.0.0","requires":{}}]"#,
            r#"[{"version":">=2.0.0","requires":{}}]"#,
            r#""not-an-array""#,
            r#"[1]"#,
            r#"[{"version":">=2.0.0","requires":{"a.b":{"bogus":true}}}]"#,
        ] {
            assert!(parse_release_relations(raw).is_err(), "应当拒绝：{raw}");
        }
    }

    #[test]
    fn mixed_relations_round_trip_in_top_level_and_release_group() {
        let note = r#"<!-- oc2-map
level_set_name = "X"
requires = { "example.base" = ">=1.0" }
relations = [
  { kind = "requires", mapid = " GAODA | GAODA | 胡闹达学 " },
  { kind = "requires", filename = "music.bundle" },
  { kind = "conflicts", filename = "old.dll", location = ['BepInEx\plugins', "BepInEx/plugins/Legacy"] },
  { kind = "conflicts", map_id = "author|map%7cname|", version = "<2.0", location = "BepInEx/plugins/Legacy/levels" },
  { kind = "compatible", map_id = "author|Map 100%25|", version = "=2.0" },
]

[[release_relations]]
version = ">=1.0"
relations = [
  { kind = "requires", filename = "music.bundle", optional = true, location = ["BepInEx/plugins/Music"] },
  { kind = "conflicts", map_id = "|other map|" },
]
-->
"#;
        let rendered = render_parsed(&parse_block(note).unwrap());
        for expected in [
            r#"{ kind = "requires", guid = "example.base", version = ">=1.0" }"#,
            r#"{ kind = "requires", map_id = "gaoda|gaoda|胡闹达学" }"#,
            r#"{ kind = "requires", filename = "music.bundle", location = ["BepInEx/plugins"] }"#,
            r#"{ kind = "conflicts", filename = "old.dll", location = ["BepInEx/plugins", "BepInEx/plugins/Legacy"] }"#,
            r#"{ kind = "conflicts", map_id = "author|map%7Cname|", version = "<2.0", location = ["BepInEx/plugins/Legacy/levels"] }"#,
            r#"{ kind = "compatible", map_id = "author|map 100%25|", version = "==2.0" }"#,
            r#"{ kind = "requires", filename = "music.bundle", optional = true, location = ["BepInEx/plugins/Music"] }"#,
            r#"{ kind = "conflicts", map_id = "|other map|" }"#,
        ] {
            assert!(rendered.contains(expected), "{expected}\n{rendered}");
        }
        assert_eq!(render_parsed(&parse_block(&rendered).unwrap()), rendered);
    }

    #[test]
    fn print_preserves_distinct_rules_for_the_same_target() {
        let note = r#"<!-- oc2-map
level_set_name = "X"

[[release_relations]]
version = ">=2"
relations = [
  { kind = "conflicts", guid = "Example.DLL", prerelease = false },
  { kind = "conflicts", guid = "example.dll", prerelease = true, location = "BepInEx/plugins/Legacy" },
  { kind = "conflicts", filename = "old.dll", location = "BepInEx/plugins/One" },
  { kind = "conflicts", filename = "old.dll", location = "BepInEx/plugins/Two" },
]
-->
"#;
        let rendered = render_parsed(&parse_block(note).unwrap());
        let parsed = parse_block(&rendered).unwrap();
        assert_eq!(parsed.release_relations[0].relations.rows.len(), 4);
        assert_eq!(render_parsed(&parsed), rendered);
        assert!(rendered.contains(r#"guid = "Example.DLL", prerelease = false"#));
        assert!(rendered.contains(r#"guid = "example.dll", prerelease = true"#));
    }

    #[test]
    fn malformed_unified_rows_are_rejected() {
        for (row, expected) in [
            (
                r#"{"kind":"requires","guid":"example.base","map_id":"author|map|"}"#,
                "只能指定",
            ),
            (
                r#"{"kind":"requires","mapid":"author|map|","map_id":"author|map|"}"#,
                "只能指定",
            ),
            (r#"{"kind":"requires","map_id":"author||中文名"}"#, "map_id"),
            (
                r#"{"kind":"requires","guid":"example.base","location":"BepInEx/plugins"}"#,
                "目录范围",
            ),
            (
                r#"{"kind":"conflicts","map_id":"author|map|","location":[]}"#,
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
    fn map_id_uses_info_identity_and_escapes_separator() {
        let mut map = metadata();
        map.author = "  Äuthor|Team  ".into();
        map.name = "  Map 100%7C ".into();
        map.name_zh = Some("  中文|图  ".into());
        let id = relations_wire::map_id(&map).unwrap();
        assert_eq!(id, "Äuthor%7Cteam|map 100%257c|中文%7C图");
        let note = format!(
            "<!-- oc2-map\nlevel_set_name = \"X\"\nrelations = [{{ kind = \"requires\", map_id = \"{id}\" }}]\n-->"
        );
        let rendered = render_parsed(&parse_block(&note).unwrap());
        assert!(rendered.contains(&format!("map_id = \"{id}\"")));
        map.name_zh = None;
        assert_eq!(
            relations_wire::map_id(&map).as_deref(),
            Some("Äuthor%7Cteam|map 100%257c|")
        );
        map.name = " ".into();
        assert_eq!(relations_wire::map_id(&map), None);
    }

    /// 生成 → 回读 → 再输出逐字节一致（生成侧与 `--print` 共用同一份格式）。
    #[test]
    fn generated_release_relations_round_trip_through_print() {
        let mut declarations = declarations();
        declarations.asset = Some("daxue_v${version}.zip".to_string());
        declarations.latest_version = Some("0.3.2".to_string());
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        declarations.release_relations.push(group(
            ">=0.4.0",
            RelationKind::Requires,
            "dev.gua.overcooked.diylevel",
            ">=0.12.0",
        ));
        declarations.release_relations.push(group(
            ">=0.5.0",
            RelationKind::Conflicts,
            "com.example.oldloader",
            ">=4.0.0",
        ));
        let generated = render_block(&metadata(), &declarations).unwrap();
        let parsed = parse_block(&generated).expect("生成的块要能被 --print 回读");
        assert_eq!(render_parsed(&parsed), generated);
    }

    #[test]
    fn legacy_block_canonicalizes_to_the_same_output_as_generation() {
        let mut declarations = declarations();
        declarations.asset = Some("daxue_v${version}.zip".to_string());
        declarations.latest_version = Some("0.3.2".to_string());
        declarations
            .relations
            .insert(
                RelationKind::Requires,
                "dev.gua.overcooked.diylevel",
                range(">=0.10.0"),
            )
            .unwrap();
        let block = render_block(&metadata(), &declarations).unwrap();
        let old = parse_block(LEGACY_DAXUE_BLOCK).expect("旧声明应可回读");
        assert_eq!(render_parsed(&old), block);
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
