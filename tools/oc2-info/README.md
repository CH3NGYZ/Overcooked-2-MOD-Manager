# oc2-info

读一份 DIYLevel 关卡集的 `info` 文件，输出可直接贴进 GitHub/Gitee Release note 的
`<!-- oc2-map -->` 声明块。

给地图作者和他们的 CI 用：`info` 里本来就有的字段（中英名、作者、info 版本号）不用
人抄，抄错的表现是「装完认不出本地关卡集」；`info` 里没有的字段（资产模板、地图包
版本、依赖与关系）由命令行或环境变量给。

> 源码随管理器一起跟踪，构建产物不进 Git。工具复用管理器的解析器、地图身份和版本规则，
> 请在管理器源码的 `tools/oc2-info` 下构建。

## 用法

```powershell
oc2-info --info <info 文件路径> [选项]   # 读 info 生成声明块
oc2-info --info <info 文件路径> --json   # 读取 mapid、关卡与资源路径
oc2-info --print <note 文件>             # 回读已有声明块，校验后重新输出
oc2-info --convert <文件或文件夹>        # 独立转换，忽略其他操作
```

### 参数

| 参数 | 是什么 | 写什么 | 不给会怎样 |
|---|---|---|---|
| `--info <路径>` | **生成声明块/读取 JSON 时必填**。`info` 文件路径 | ZIP 里 `BepInEx/plugins/OC2DIYLevel/levels/<集>/info` 解出来的文件 | 报错退出（2） |
| `--zh <名字>` | 简中展示名 | 例 `"胡闹达学"` | 用 info 的 `levelSetNameZH` |
| `--zh-tw <名字>` | 繁中展示名 | 例 `"胡鬧達學"` | 不写这一行 |
| `--en <名字>` | 英文展示名 | 例 `"GAODA"` | 用 info 的 `levelSetName` |
| `--ko <名字>` / `--ja <名字>` | 韩/日展示名 | 例 `"GAODA"` | 不写这一行 |
| `--group-zh <名字>` | 简中分组名（管理器按它给地图分桶） | 例 `"胡闹达学系列"` | 用 `author` |
| `--group-zh-tw <名字>` | 繁中分组名 | 同上 | 不写这一行 |
| `--group-en <名字>` | 英文分组名 | 例 `"GAODA"` | 用 `author` |
| `--group-ko <名字>` / `--group-ja <名字>` | 韩/日分组名 | 同上 | 不写这一行 |
| `--note <文字>` | 卡片上的**单语言**说明（兜底） | 例 `"共 2 张关卡。需要 DIYLevel 框架。"` | 不写 `note` 行 |
| `--note-zh <文字>` | 简中卡片说明 | 同上 | 不写这一行 |
| `--note-zh-tw <文字>` | 繁中卡片说明 | 同上 | 不写这一行 |
| `--note-en <文字>` / `--note-ko` / `--note-ja` | 英/韩/日卡片说明 | 同上 | 不写这一行 |
| `--asset <模板>` | 资产名模板，**必须含 `${version}`** | 例 `"daxue_v${version}.zip"` | 不写 `asset` 行（管理器退回源文档的 `asset_rules`） |
| `--latest <版本>` | 作者指定的**地图包版本**（块里写成 `latest_mapset_version`） | 例 `"0.3.2"` | 不写，管理器按资产名里的版本号取最大 |
| `--requires <GUID或地图ID> [区间]` | 必须安装匹配的插件或地图集 | 例 `--requires com.example.base ">=1.0"` | 不生成此条关系 |
| `--compatible <GUID或地图ID> [区间]` | 如果装了，版本必须符合区间 | 例 `--compatible com.example.base ">=1.0,<2.0"` | 不生成此条关系 |
| `--conflicts <GUID或地图ID> [区间 [目录...]]` | 安装了目标且版本命中就排斥；可列出多个限定目录 | 例 `--conflicts com.example.oldloader "*" "BepInEx/plugins/Legacy"` | 不生成此条关系 |
| `--requires filename:<文件名> [目录...]` / `--conflicts filename:<文件名> [目录...]` | 按精确文件名声明依赖或排斥；可列出多个限定目录 | 例 `--requires filename:music.bundle` | 不生成此条关系 |
| `--relations-for <区间>` | **按版本覆盖**，后续关系只在该区间生效（可重复） | 例 `">=0.4.0"`，不能是 `*` 或空，每组至少一条关系 | 关系全部写在块的顶层（对所有版本生效） |
| `--json` | 单行 JSON，含地图身份 `mapid`、关卡列表、内部路径及外部引用 | — | — |
| `--convert <路径>` | 独立将 LZMA UnityFS Bundle 转为 LZ4HC3，文件夹递归扫描所有文件 | 一个文件或文件夹；忽略其他参数和 `OC2_MAP_*` 环境变量 | 不给则执行原有读取/回读操作 |
| `--print <文件>` | 回读模式：解析该 note 里的 `<!-- oc2-map -->` 块（含 `[[release_relations]]`）并重新输出 | 一份 Release note 的 markdown 文件 | 报错退出（2）；与 `--info` / `--json` 互斥；存在 `--convert` 时忽略本操作 |
| `--help` / `-h` | 打印完整说明 | — | — |

关系参数可以重复，也可以混用三种目标。**地图 ID 和版本区间要加引号**，否则 `|` 或 `>` 可能被当成管道或重定向。
要限定 GUID 或地图集冲突的目录，但不限版本时，用 `"*"` 占住区间的位置。

`--relations-for` 之后的 `--requires` / `--compatible` / `--conflicts` 归入该组，
直到下一个 `--relations-for`；写在第一组前的关系归入顶层（见「按版本覆盖关系」）。

退出码：`0` 成功；`1` 读取/解析/参数内容有误；`2` 参数形式错误。
stdout 只有结果（方便重定向），提示与警告都在 stderr。

## 关系：requires / compatible / conflicts

声明块使用 `relations` 数组。每条写一个 `kind`，目标从 `guid`、`mapid`、`filename`
中选一个。普通文件、地图和 MOD 都写入同一个 `relations` 数组；带 SHA-256 的旧规则另见兼容说明。

| `kind` | 目标不存在时 | 目标存在、版本在区间内 | 目标存在、版本不在区间内 |
|---|---|---|---|
| `requires` | **缺依赖** | 满足 | **缺依赖**（版本不符） |
| `compatible` | 不管 | 满足 | **不兼容 → 要求卸载** |
| `conflicts` | 不管 | **冲突 → 要求卸载** | 满足 |

所以「不许装某个插件」用 `conflicts` + `*`（任何版本都算冲突）；
「只有装了某插件才允许，且版本必须够」用 `requires`；
「装了就得是新版，旧版必须先卸」用 `compatible`。

### `relations` 字段

`relations` 整个数组可省略。数组中的每条关系按下表填写：

| 字段 | 必填？ | 填写规则 |
|---|---|---|
| `kind` | 必填 | `requires`、`compatible`、`conflicts`。`filename` 不支持 `compatible`。 |
| `guid` / `mapid` / `filename` | 三选一 | MOD 的插件 GUID、地图身份、精确文件名（含 DLL 或普通文件，不含路径或通配符）。GUID 不受 DLL 改名影响。 |
| `version` | 选填，仅 GUID / 地图 | 如 `">=1.0,<2.0"`。省略、`""` 或 `"*"` 不限版本。文件名关系不写此字段。 |
| `location` | 选填 | 游戏相对目录字符串或非空数组，仅匹配直接父目录。GUID / 地图只在 `conflicts` 使用；`filename` 的 `requires` 和 `conflicts` 均可使用。文件名和 GUID 冲突默认 `BepInEx/plugins`，地图冲突默认不限制目录。文件名作用域限于插件目录及其子目录，排除专用地图目录。 |
| `optional` | 选填，仅 `requires` | 布尔值；默认 `false`，设为 `true` 时缺失不会阻止安装。 |
| `prerelease` | 选填，仅 GUID / 地图 | `true` 仅匹配预发布，`false` 仅匹配正式版，省略不限制。地图声明保留旧 `requires` 中的写法；MOD 仓库的 `requires` 不接受此字段。 |

`mapid` 可直接复制目标地图 `oc2-info --info <文件> --json` 的输出。格式为
`作者|英文集名|中文集名`，三段分别裁去首尾空白并保留原始大小写，段内 `%` 和 `|`
分别转义为 `%25` 和 `%7C`。英文集名必填，作者或中文集名可以为空。换发布源不改变地图身份；匹配时仍忽略英文字母大小写，旧小写 ID 不用改。

`hash` 仅用于 `filename` 关系；`filepath` 不写入 `relations`，仅用于下文的旧格式。

### PowerShell 示例

下面用 `oc2-info` 表示已加入 PATH 的 exe，也可以换成 `.\oc2-info.exe` 的实际路径。

```powershell
# 如果终端不是 UTF-8，先设置它，避免管道误读中文。
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

# 从目标地图的 info 读取地图集 ID，不必手拼。
$targetMapId = (oc2-info --info .\info_old_map --json | ConvertFrom-Json).mapid

# 排斥旧 MOD、旧版地图集，以及两个目录里的同名文件。
oc2-info --info .\info_my_map `
    --conflicts com.example.oldloader ">=4.0.0" "BepInEx/plugins/Legacy" "BepInEx/plugins/OldMods" `
    --conflicts $targetMapId ">=1.0,<2.0" "BepInEx/plugins/DIYLevel/levels" "BepInEx/plugins/Legacy/levels" `
    --conflicts filename:obsolete.json "BepInEx/plugins/Legacy" "BepInEx/plugins/Cache"

# 依赖另一张地图和普通音乐文件（例如梨图的音乐包）；请替换为真实 ID、文件名和目录。
oc2-info --info .\info_my_map `
    --requires 'author|music collection|音乐集' ">=1.0" `
    --requires filename:music.bundle "BepInEx/plugins/Music" `
    --compatible com.example.extra ">=2.0"

# 不限版本；地图不限目录，文件和插件默认只检查 BepInEx/plugins 本层。
oc2-info --info .\info_my_map `
    --conflicts com.example.oldloader `
    --conflicts $targetMapId `
    --conflicts filename:old.dll
```

地图的 `location` 填**地图集目录的直接父目录**（通常是框架的 `levels` 目录），不要填 ZIP、
`info` 文件或地图集目录本身。GUID 填 DLL 的直接父目录；`filename` 填文件的直接父目录。
列多个目录时，命中任意一个即可，不递归。

### 文件 SHA-256（可选）

在 `--requires filename:…` 或 `--conflicts filename:…` 的目录参数后加 `--hash <SHA-256>`。
只有**指定目录中的同名文件**且 **SHA-256 一致**才匹配，不递归，也不搜索改名或移位的副本。
哈希是 64 位十六进制，输入不区分大小写；不写哈希时仍按文件名和目录判断。

```powershell
$required = (Get-FileHash .\music.bundle -Algorithm SHA256).Hash
$conflicting = (Get-FileHash .\old-music.bundle -Algorithm SHA256).Hash
oc2-info --info .\info_my_map `
    --requires filename:music.bundle "BepInEx/plugins/Music" --hash $required `
    --conflicts filename:music.bundle "BepInEx/plugins/Music" "BepInEx/plugins/Legacy" --hash $conflicting
```

生成的 `relations` 条目有 `filename`、可选 `location` 和 `hash`。`OC2_MAP_RELATIONS`、
`OC2_MAP_RELEASE_RELATIONS` 和 `--print` 也支持这个字段。不要给 GUID 或地图 ID 加 `hash`。
安装端须使用支持此字段的管理器；只更新 exe 不会给旧管理器增加匹配能力。

### 兼容旧文件冲突

新声明不需要 `--file-conflict` 或 `filepath`。已有脚本的 `--conflicts <文件名> <完整游戏相对路径> [SHA-256]`、
旧 `OC2_MAP_CONFLICTS` 和已有声明的 `filepath` / `hash` 仍可读。无哈希且文件名与路径末尾一致时，
输出为统一 `filename` 关系。只有需要按内容识别改名或移位的文件时，才用旧哈希写法：

```powershell
$hash = (Get-FileHash .\old-layout.json -Algorithm SHA256).Hash
oc2-info --info .\info_my_map --conflicts old-layout.json "BepInEx/plugins/Legacy/old-layout.json" $hash
```

带哈希的旧规则不能无损改成目录匹配，工具会保留旧 `conflicts` 表或 `file_conflicts` 数组。
旧路径写法不支持 DLL 或专用地图目录。

### 区间写法

块里的值是 pip 风格的 **version 表达式**，逗号 = 同时满足：

| 写法 | 含义 |
|---|---|
| `">=0.10.0"` | 下限（含） |
| `">0.10.0"` | 下限（不含） |
| `"<=2.0"` | 上限（含） |
| `"<2.0"` | 上限（不含） |
| `">=1.0,<2.0"` | 两端都要（推荐：2.0 之前的版本才满足） |
| `"==1.2.3"` | 精确等于（`=1.2.3` 也接受，输出统一成 `==1.2.3`） |
| `"!=1.2.3"` | 排除这个版本 |
| `"*"` / `""` | 不限制版本 |

**不支持 `~=`**：那不是一个能稳定比较的区间，报错时会直接给出 `>=x,<y` 的替代写法。
裸版本号（`"1.0"`）是错误写法：要精确等于就写 `"==1.0"`，否则报「缺少比较符」。

语法与匹配规则全部来自 `src-tauri/src/version_range.rs`（本工具 `#[path]` 原样编进来，
不另写一套）：**工具放行的写法，管理器一定读得懂**。

### 高级字段与 CI

用 `OC2_MAP_RELATIONS` 传入与输出同形的 JSON 数组，支持地图、精确文件名和 GUID：

```powershell
$env:OC2_MAP_RELATIONS = @'
[
  {"kind":"requires","mapid":"GAODA|GAODA|胡闹达学","version":">=0.3.1"},
  {"kind":"requires","filename":"music.bundle","optional":true},
  {"kind":"conflicts","guid":"com.example.oldloader","version":">=2.0","prerelease":true},
  {"kind":"conflicts","filename":"BundledDependency.dll","location":["BepInEx/plugins","BepInEx/plugins/Legacy"]}
]
'@
oc2-info --info .\info_x
```

旧环境变量里的 GUID 选项与普通文件冲突也可以混写：

```powershell
$env:OC2_MAP_CONFLICTS = '{"com.example.plugin":{"version":">=4.0.0","prerelease":true,"location":"BepInEx/plugins/Legacy"},"common-old":{"filepath":"BepInEx/plugins/Legacy/common-old"}}'
$env:OC2_MAP_REQUIRES  = '{"com.example.base":{"optional":true}}'
oc2-info --info .\info_x
```

- `prerelease`：不写 = 正式版与预发布版都算；`true` = 只匹配预发布版；
  `false` = 只匹配正式版。用来表达「正式版与测试版互斥」（同一个 GUID 的两条发布线
  各声明一条 `conflicts`，各自带 `prerelease = true` / `false`）。
- `optional`：只对 `requires` 有意义（缺失时不提示、不显示按钮）。写在
  `compatible` / `conflicts` 上会被拒绝 —— 「可选的冲突」自相矛盾。

旧的两端写法 `{"GUID":{"min_version":"4.0.0","max_version":"4.9.0"}}` 继续接受，
读进来折成 `{"GUID":{"version":">=4.0.0,<=4.9.0"}}`；块里则**只输出** `version` 一种形态。

## 分组名（group_i18n）

管理器按 `group_i18n` 给地图分桶（地图安装页的三层结构：源 → 分组 → 卡片）。
块里没写分组时解析侧退回展示名 —— 那样每张图各自成一类，同一个作者的十几张
图在界面上就是十几个只有一张的分组。

所以生成端默认把 `group_i18n` 的 `zh-CN` 与 `en` 都写成 **作者名**：一个作者的
地图天然是一组，作者不用每张图手填一次。作者名是空串时不写（写空串等于一组
没有名字的地图，不如让管理器退回展示名）。要按系列拆分、或分组想用比 `author`
更完整的显示名时，再用 `--group-*` / `OC2_MAP_GROUP_I18N_*` 覆盖 —— 显式给了
哪个语言就只覆盖哪个语言，其余语言继续用默认值。

默认值只有中英两种语言：其余语言留空交给前端的回退链，硬填别的语言只会让
界面在该语言下显示一个错语言的分组名。分组名只影响分桶，不参与身份（改它不会
变成一张新地图）。

## 卡片说明（note / note_i18n）

`note_i18n.<语言>` 是**地图卡片下方那句短说明**（`共 2 张关卡。需要 DIYLevel 框架。`
这种），五语各一行；`note` 是它的单语言兜底。两者都不给时卡片显示
「此地图暂无说明」。

块**外面**的正文是另一回事：它是这个版本的更新日志，管理器剥掉块之后原样显示在
版本详情的「提交日志」里。工具只负责块，正文发布时自己写。

只写作者真正翻过的语言：缺的语言由管理器的回退链处理（`zh-CN` → 单语言 `note`
→ 任一可用语言），硬填别的语言只会让界面在该语言下显示一句错语言的说明。

## 环境变量（全部可选，空字符串视同未设置）

| 变量 | 含义 |
|---|---|
| `OC2_MAP_NAME_I18N_ZH_CN` / `_ZH_TW` / `_EN` / `_KO` / `_JA` | 展示名（缺省 = info 里的中英名） |
| `OC2_MAP_GROUP_I18N_ZH_CN` / `_ZH_TW` / `_EN` / `_KO` / `_JA` | 分组名（缺省 = 作者名，只写中英两语） |
| `OC2_MAP_NOTE` | 卡片单语言说明（兜底） |
| `OC2_MAP_NOTE_I18N_ZH_CN` / `_ZH_TW` / `_EN` / `_KO` / `_JA` | 各语言卡片说明 |
| `OC2_MAP_ASSET` | 资产名模板，**必须含 `${version}`** |
| `OC2_MAP_LATEST_VERSION` | 作者指定的最新版本号 |
| `OC2_MAP_REQUIRES` | 依赖的 JSON 对象：`{"GUID": "version 表达式"}` 或 `{"GUID": {…}}` |
| `OC2_MAP_COMPATIBLE` | 兼容关系，同上 |
| `OC2_MAP_CONFLICTS` | GUID 排斥关系，支持 `version` / `prerelease` / `location`，也支持文件名键及 `{ "filepath": "…", "hash": "…" }` |
| `OC2_MAP_RELATIONS` | 统一关系 JSON 数组，每项写 `kind` 和 `guid` / `mapid` / `filename` 三者之一 |
| `OC2_MAP_RELEASE_RELATIONS` | 按版本覆盖的关系组，接受 JSON 数组或单对象，见「按版本覆盖关系」 |

命令行优先于环境变量：同 `kind` 和目标的 GUID / 地图规则被替换；统一的文件名规则只覆盖同 `kind`、
同文件名和同目录的部分，其他目录保留。

## 输出示例

一张只有依赖的图（`blni_v2.1`，真实 info）：

```text
<!-- oc2-map
level_set_name        = "nono"
level_set_name_zh     = "小no"
author                = ""
name_i18n.zh-CN       = "小no"
name_i18n.en          = "nono"
note_i18n.zh-CN       = "共 3 张关卡。需要 DIYLevel 框架。"
note_i18n.en          = "3 levels. Requires the DIYLevel framework."
asset                 = "blni_v${version}.zip"
latest_mapset_version = "2.1"
latest_info_version   = "2.1"
relations             = [{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0" }]
-->
```

块里最后两个版本号含义不同（详见后面「两个版本字段」）：
`latest_mapset_version` 是作者用 `--latest` 定的地图包版本；
`latest_info_version` 是这份 `info` 自报的版本号，工具自动写、作者不用管。
这张图两者都是 `2.1`，因为作者升包时把 info 一起改了。

作者是空串的那张图没有 `group_i18n` 行（空串不写，让管理器退回展示名）。
下面这张作者非空，分组名就默认是作者名：

三种关系都有的样子（GUID 是示例，换成真实的）：

```text
<!-- oc2-map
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
relations             = [{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0" }, { kind = "compatible", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0,<=0.11.9" }, { kind = "conflicts", guid = "com.example.oldloader", version = ">=4.0.0" }, { kind = "conflicts", guid = "oc2.oc2diylevelruntimewloader", version = ">=4.0.0", prerelease = true }]
-->
```

`<!-- oc2-map` 与 `-->` 之间是 TOML。`relations` 的每个元素是一张内联表，可在数组中分别写同一 GUID 的正式版与预发布条件。

## 两个版本字段

块里可能同时出现两个版本号，它们回答的是不同问题：

| 字段 | 谁给 | 是什么 | 不给会怎样 |
|---|---|---|---|
| `latest_mapset_version` | 作者用 `--latest` / `OC2_MAP_LATEST_VERSION` | 这个**地图包**（Release）的版本 | 不写这一行，管理器按资产名里的版本号取最大 |
| `latest_info_version` | 工具从 `info` 读完自动写，无条件 | 包里的 `info` 是**哪一版** | 不会缺：info 一定带版本号 |

平时两者相同（作者按惯例一起升）。不同的典型场景：作者把包升到 `0.7`、发了更高的
Release tag，却忘了改 `info` 里的版本号（还是 `0.69`）。这时管理器拿装好的 info
版本与块里的 `latest_info_version` 比 —— 相等就认「已是最新」，不会再一直显示可更新。

`latest_mapset_version` 是当前键名，**旧名 `latest_version` 仍能回读**（已经发布的
Release note 写的是旧名）：`--print` 校验通过，重排后统一输出新键名；两个名字同时
出现在一个块里算写重，会报错。

## 回读已有块（`--print`）

发布前想确认「手上这份 note 的块是对的」，或者想把别人的块统一成新语法：

```powershell
oc2-info --print .tmp\notes\daxue.md
```

只读文件、不修改：输出是校验并重排后的块，支持管理器示例里的 `[conflicts]` 表头。
块外正文不输出（老 note 里的旧名
`latest_version` 会被改写成 `latest_mapset_version`）。任何一处写错
（未知字段、缺字段、坏区间、`~=`、`[[release_relations]]` 缺 `version`）都会当场
报错并以退出码 `1` 结束 —— 不用等发布完才发现管理器解析不了。

### 按版本覆盖关系：`[[release_relations]]`

同一张图换过依赖时，可用版本区间限定一组 `relations`。例如 `>=0.4.0` 起要求
DIYLevel `>=0.12`。命中时该组完整替换顶层关系，未命中时使用顶层关系。

`--relations-for` 可重复。它之后的 `--requires`、`--compatible`、`--conflicts` 归入该组，
直到下一个 `--relations-for`。写在第一组之前的关系归入顶层。

```powershell
.\tools\oc2-info\target\release\oc2-info.exe --info .tmp\qyq\info\info_daxue `
    --asset 'daxue_v${version}.zip' --latest 0.3.2 `
    --requires dev.gua.overcooked.diylevel ">=0.10.0" `
    --relations-for ">=0.4.0" `
    --requires dev.gua.overcooked.diylevel ">=0.12.0" `
    --conflicts filename:common-old "BepInEx/plugins/Legacy"
```

块尾会多出这一段（`--print` 回读出来也是这个形态，逐字节一致）：

```text
relations             = [{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.10.0" }]

[[release_relations]]
version = ">=0.4.0"
relations = [{ kind = "requires", guid = "dev.gua.overcooked.diylevel", version = ">=0.12.0" }, { kind = "conflicts", filename = "common-old", location = ["BepInEx/plugins/Legacy"] }]
-->
```

CI 里也可用 `OC2_MAP_RELEASE_RELATIONS`。每组接受 `relations` 数组和旧关系对象：

```powershell
$env:OC2_MAP_RELEASE_RELATIONS = @'
[
  {"version": ">=0.4.0", "relations": [{"kind":"requires","guid":"dev.gua.overcooked.diylevel","version":">=0.12.0"}]},
  {"version": ">=0.5.0", "relations": [{"kind":"conflicts","filename":"common-old","location":["BepInEx/plugins/Legacy"]}]}
]
'@
oc2-info --info .\info_daxue --asset 'daxue_v${version}.zip' --latest 0.3.2
```

规则：

- 环境变量的组排在命令行组之前，组内顺序就是输出顺序（不排序、不合并）；
- 任何两组 `version` 重复都报错 —— 同区间谁覆盖谁取决于顺序，与其猜不如判成写错；
- 覆盖组的区间**不能是 `*` 或空**：管理器会把「不限版本」的覆盖表整张丢掉
  （它等价于直接改顶层表），所以在生成阶段就拦下来；
- 每组至少要有一条关系，只写 `--relations-for` 不写关系是参数错误（退出码 2）。

`--print` 保留数组各条规则及其顺序，同一 GUID 可按发布线或目录写多条。同组带 SHA-256
的旧文件规则仍写在 `conflicts` 表。

## BAT 脚本（Windows）

`oc2-info.bat` 是调用 exe 的包装：切到 UTF-8 代码页（否则中文输出是乱码）、
定位 exe、原样转发参数，结束时还原代码页。参数与 `--help` 完全一致：

```bat
oc2-info.bat --info "D:\daxue\info" ^
    --asset "daxue_v${version}.zip" --latest 0.3.2 ^
    --requires dev.gua.overcooked.diylevel ">=0.10.0"
```

三种关系一起写：

```bat
oc2-info.bat --info "D:\x\info" --asset "x_v${version}.zip" ^
    --requires   dev.gua.overcooked.diylevel ">=0.10.0" ^
    --compatible dev.gua.overcooked.diylevel ">=0.10.0,<0.12.0" ^
    --conflicts  com.example.oldloader      ">=4.0.0" "BepInEx/plugins/Legacy" ^
    --conflicts  "author|old map|" "*" ^
    --conflicts filename:common-old "BepInEx/plugins/Legacy"
```

不带参数直接双击/运行会打印完整帮助。**这个 `.bat` 故意全是 ASCII**：
cmd.exe 解析含非 ASCII 字节的批处理文件时会按字节算偏移、却按活动代码页解码，
UTF-8 中文注释会把后面每一行都错位（实测报 `'o.bat' 不是内部或外部命令`）。
中文说明因此放在 `--help`（由 exe 输出）和这份 README 里，脚本本身不含中文。

## 实例：`CH3NGYZ/oc2` 三张图的 Release note

管理器内置的 `community-maps` 地图源读的就是 `github.com/CH3NGYZ/oc2` 的
`daxue` / `chan` / `blni` 三个 Release，三份 note 都由本工具生成。以 `daxue` 为例
（参数里有中文时直接调 exe，别走 `.bat`：cmd 在脚本执行前就按当前代码页解析完了命令行）：

```powershell
.\tools\oc2-info\target\release\oc2-info.exe --info D:\qyq\info_daxue `
    --asset 'daxue_v${version}.zip' --latest 0.3.2 `
    --zh '胡闹达学' --zh-tw '胡鬧達學' --en 'GAODA' --ko 'GAODA' --ja 'GAODA' `
    --note-zh '共 2 张关卡。需要 DIYLevel 框架。' `
    --note-zh-tw '共 2 張關卡。需要 DIYLevel 框架。' `
    --note-en 'Two levels. Requires the DIYLevel framework.' `
    --note-ko '레벨 2개. DIYLevel 프레임워크가 필요합니다.' `
    --note-ja 'レベル 2 種。DIYLevel フレームワークが必要です。' `
    --requires dev.gua.overcooked.diylevel ">=0.10.0"
```

`chan` 多一条 `--requires oc2.oc2diylevelruntimewloader ">=3.10.2"`，`blni` 的作者是
空串（官方导出就是这样，别补）。把输出贴进发布正文即可：

```powershell
gh release create daxue -R CH3NGYZ/oc2 --title "胡闹达学" --notes-file .tmp\notes\daxue.md .tmp\qyq\daxue_v0.3.2.zip
```

正文第一段（更新说明）自己写，元数据块紧跟在空行之后 —— 块外的文字就是版本详情里
的「提交日志」。

## 当前状态

管理器**已经在解析**这段块：`maps.toml` 里 `mode = "release-tags"` 的地图源会读该
仓库全部 Release，逐个解析 note 里的块生成地图条目 —— 一个 tag 一张图，块里的
`asset` 决定版本列表怎么从这个 Release 的资产里拆。两个版本字段都读进地图条目：
`latest_mapset_version`（旧名 `latest_version` 兼容）是包版本，`latest_info_version`
是 info 版本，一起决定「装好之后还算不算最新」。卡片说明取 `note_i18n`，块外
正文进版本详情的「提交日志」。没有块的 Release 会被跳过（普通更新说明可以和地图
混在同一个仓库里）。

管理器在 `src-tauri/src/map_note/relations.rs` 读取关系。工具复用 `src-tauri/src/version_range.rs`
校验版本区间。`--print` 回读旧关系表、`relations`、`file_conflicts`、多语言子表、
`level_names`、`asset_versions` 和 `[[release_relations]]`，再统一关系字段格式。

## 构建

```powershell
cd tools/oc2-info
cargo build --release --locked
cargo test --locked
# Windows exe：.\target\release\oc2-info.exe

$env:OC2_INFO_CHANMAO = 'D:\maps\info_chanmao' # 馋猫 3.1.1 的真实 info
cargo test --locked --test level_names_cli -- --ignored
```

从 `tools/oc2-info` 运行 Cargo，默认产物位于 `tools/oc2-info/target/`，整个目录不纳入 Git。
BAT 默认从 `target/release/` 查找 exe。若指定了其他 `--target-dir`，可以直接运行那里的
`release/oc2-info.exe`，或通过 `OC2_INFO_EXE` 指定位置。

## 为什么这样接解析器

`src/main.rs` 用 `#[path]` 复用应用的 `asset_bundle.rs`、`locale_tag.rs` 和 `version_range.rs`；只读构建再用 `extern crate self as xz2;` 接纯 Rust 兼容层：

- 解析逻辑只有一份（UnityFS 容器、LZMA 块、SerializedFile 类型树都踩过坑，
  复制一份必然漂移）；
- 代价是应用侧改 `asset_bundle.rs` / `locale_tag.rs` 时，本 crate 可能编译失败
  （响亮地坏，不是静默不一致）。**改完那两个文件记得回来跑一次本 crate 的构建**。

默认构建启用 `bundle-recompression`，使用与管理器一致的原生 xz2/liblzma 解码和 LZ4HC3 编码，需要 C 工具链。遇到「此构建为只读版」时，运行上方的默认构建并使用该路径的可执行文件。若需要纯 Rust 只读版，请在工具目录运行 `cargo build --release --no-default-features --target-dir ../../.tmp/oc2-info-readonly-target`，以便保留默认版产物。
历史只读解码对照观察到纯 Rust 较慢，具体性能随输入而变；不据此承诺当前转换速度。

## 已知会打警告的情况

`info` 里的版本号与 `--latest` / `OC2_MAP_LATEST_VERSION` 不一致时打一条警告
（例如某个 tag 的资产名写 `v0.3.2`、`info` 里却是 `0.3.1`）。以资产名为准，
警告只是提醒作者号没对齐，退出码仍是 0 —— 这时块里 `latest_mapset_version` 与
`latest_info_version` 会不一样，恰好就是管理器需要的两个值。

## JSON 内置路径与元数据

`oc2-info --info "<info路径>" --json` 保留 `name` / `name_zh` / `author` / `version`，并输出 `uid` / `base_uid` / `levels`，以及以下字段。

- `mapid`：目标地图身份，可直接用于 `OC2_MAP_RELATIONS` 与声明块中的地图关系。
- `bundle_path`：AssetBundle对象的m_AssetBundleName原值，例如`pear/info_pear`。
- `folder_name`：内置路径的目录部分，例如`pear`；`file_name`为`info_pear`。缺少声明时为null，不按本地目录猜测。
- `local_folder_name`：本次输入文件的父目录名，和内部声明分开。
- `string_paths`：不超过1MiB的ScriptableObject/AssetBundle对象中带斜杠的字符串，包含document/object_id/field/value。可能包含Unity工程资源路径，不代表运行时文件依赖。
- `external_references`：序列化文件原始外部引用表（document/file_id/path），通常是archive:/cab-…，不自动解析成本地文件夹。

普通声明和 `--json` 从磁盘按块读取包含序列化元数据的条目，并跳过独立的纹理和资源流。默认构建对 LZMA 使用与转换相同的流式解码，外部流再大也无需整包展开到内存。单个序列化条目仍有 128 MiB 上限。`--json` 输出单行 JSON。已用真实梨之盛宴 `info_pear` 验证 `bundle_path=pear/info_pear`、11 关、5 条外部引用和 1189 条字符串路径。


## 原地转换：--convert <文件或文件夹>

```powershell
# 转换单个 info 或场景 Bundle
oc2-info --convert "D:\maps\pear\info_pear"
# 递归扫描这个文件夹里的所有文件，不依赖扩展名或 info 文件名
oc2-info --convert "D:\maps"
# 只执行转换；--info、--json、--print、--help 等其他操作都会被忽略
oc2-info --info "不存在的文件" --json --convert "D:\maps" --print "不存在的说明.md"
```

`--convert` 必须紧跟一个文件或文件夹路径，只能给一次。它在解析其他参数、关系、环境变量之前执行，因此其他操作的缺参/无效值或无效 `OC2_MAP_*` 不影响转换；不会生成 JSON 或 Release 声明块。旧的无值写法 `--info ... --convert` 不再接受。路径以 `-` 开头时请使用 `./文件名` 或绝对路径。

这是显式写操作。文件输入只处理自身；文件夹输入递归检查全部普通文件，包括无扩展名和隐藏文件。复用应用的头部/块表读取器判断是否为 UnityFS Bundle、数据块是否包含 LZMA；不跟随符号链接或目录联接。普通文件、已有 LZ4/LZ4HC（含 LZ4HC3）以及未压缩 Bundle 跳过，不重新编码、不写盘。场景 Bundle 无须包含地图集 info 对象。

管理器和小工具共用流式转换器。它每次解码 128 KiB，立刻压缩并写入临时文件，随后分块回读校验全部解码字节的 SHA-256 和内部目录，再替换源文件。编码使用 LZ4HC 级别 3，压缩不划算时保留未压缩块。支持 UnityFS v6 单 LZMA 数据块，最大解压大小取决于格式的 32 位块长字段。LZMA 解码器内存上限为 128 MiB。损坏或不支持的文件会报出路径，保留源文件并继续处理目录中的其他文件。

临时输出和备份创建在源文件同目录，写入并 sync 后重新确认源未变化，再同目录原子替换并回读比较；回读失败尝试恢复备份，恢复失败保留备份并报告路径。成功清理本次临时文件。转换期间不要让其他程序编辑同一文件；源目录需要写权限与足够的临时空间。

进度、跳过提示和最终汇总写 stderr，stdout 为空。汇总给出扫描文件数、转换数、非 UnityFS 跳过数、非 LZMA 跳过数、链接跳过数和失败数。全部转换/跳过成功退出 `0`；任一处理失败退出 `1`；`--convert` 缺路径、空路径或重复给出退出 `2`。只读构建（`--no-default-features`）拒绝转换并退出 `1`。首次执行需承担 LZMA 解码、HC 编码和内容校验成本。

### 2026-11-12 独立转换验收

- 源职责：`src/convert.rs` 负责参数优先级、递归扫描和汇总，`src/convert/replace.rs` 负责已有安全替换；`tests/convert_cli.rs` 调真实二进制验收。未改共享 `src-tauri` 源码。
- 工具目录执行 `cargo fmt -- --check`、`cargo check --locked`、`cargo build --release --locked` 通过；默认 `cargo test --locked` 为 64 单测 + 7 CLI 测试通过、3 个共享真实夹具测试默认忽略；`--no-default-features` 为 59 单测 + 2 CLI 测试通过、2 个默认忽略。CLI 覆盖混合递归、前/后块表、LZ4/HC/未压缩跳过且 mtime 不变、无扩展名/中文空格路径、无效其他操作/环境变量、缺参/重复、损坏/不支持布局后继续、只读文件、Windows 联接循环及只读构建拒绝转换。
- Release 实跑：原始梨地图 v11.0 ZIP 内的 LZMA `s_pear_1` 副本转换成功；真实 blni v2.1 info 原始为 LZ4，先保留原解码内容和目录重打包成单 LZMA 块再验证。独立 Python `lzma`/`lz4.block` 解码确认容器目录、元数据哈希、每个内部文件及完整数据的 SHA-256 前后一致；info JSON、正常声明块 TOML/`--print` 回读一致。原始 ZIP 和源 info SHA-256 未变。
- 目录实跑扫描 4 个文件、转换 1、跳过普通文件 2、跳过已转换 Bundle 1、失败 0；再次扫描转换 0，所有内容和 mtime 一致，无临时文件残留。单文件转换约 0.125 秒、目录转换约 0.033 秒、再次扫描约 0.022 秒，仅单次本地观察，不是性能基准。纯 ASCII BAT 转发 `--convert <路径>` 退出 0。
- 证据：`.tmp/oc2-info-convert-20261112-087d0d57/results.json` 及同目录 stdout/stderr；较早验收失败源于旧样本已经是 LZ4/HC，没有把它计作 LZMA 转换通过。首次原生构建 MSVC 创建临时文件失败，本次用仓库 `.tmp/oc2-info-native-temp` 作为进程 `TEMP`/`TMP` 后通过；未修改系统环境变量。
- 未验 Unity 游戏加载、macOS、CI、强杀/断电恢复；不支持的转换布局保持报错并保留原文件。
