# oc2-info

读一份 DIYLevel 关卡集的 `info` 文件，输出可直接贴进 GitHub/Gitee Release note 的
`<!-- oc2-map -->` 声明块。

工具从 `info` 读取中英名、作者和关卡名。用 `--json` 查看包内版本，发布时用
`--asset-version` 逐项登记地图包版本和对应的 info 版本。地图 ID 和关系由作者指定。

> 源码随管理器一起跟踪，构建产物不进 Git。工具复用管理器的解析器、地图身份和版本规则，
> 请在管理器源码的 `tools/oc2-info` 下构建。

## 用法

```powershell
oc2-info --info <info 文件路径> [选项]   # 读 info 生成声明块
oc2-info --info <info 文件路径> --json   # 读取 info 版本、关卡与资源路径
oc2-info --print <note 文件>             # 回读已有声明块，校验后重新输出
oc2-info --convert2lz4hc3 <文件或文件夹>  # LZMA 转 LZ4HC3
oc2-info --convert2lzma <文件或文件夹>    # LZ4/LZ4HC 转 LZMA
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
| `--note-file-zh <路径>` | 从文件原样读取简中卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-zh-tw <路径>` | 从文件原样读取繁中卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-en <路径>` | 从文件原样读取英文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-ko <路径>` | 从文件原样读取韩文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-ja <路径>` | 从文件原样读取日文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-de <路径>` | 从文件原样读取德文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-fr <路径>` | 从文件原样读取法文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-it <路径>` | 从文件原样读取意大利文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-es-es <路径>` | 从文件原样读取西班牙文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-ru <路径>` | 从文件原样读取俄文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-pl <路径>` | 从文件原样读取波兰文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--note-file-pt-br <路径>` | 从文件原样读取巴西葡萄牙文卡片说明 | UTF-8 文本文件 | 不写这一行 |
| `--asset <模板>` | 资产名模板，**必须含 `${version}`** | 例 `"daxue_v${version}.zip"` | 不写 `asset` 行（管理器退回源文档的 `asset_rules`） |
| `--latest <地图包版本>` | 只写 `latest_mapset_version` 供作者核对 | `--latest 0.3.2` | 未设置环境变量时省略 |
| `--asset-version <地图包版本> <info版本>` | 每次登记一项 `asset_versions`，从旧到新重复，末项最新 | `--asset-version 0.3.2 0.3.1` | 不写版本表，不猜包版本 |
| `--mapid <ID>` | 为当前地图明确登记稳定关系 ID；同一地图所有版本保持一致 | 例 `community.breakfast` | 不写 `mapid`，其他地图不能按 ID 依赖它 |
| `--relations-for <区间>` | 开始一组按**当前地图包版本**选择的完整关系覆盖 | 例 `">=1.0,<=2.0"` | 后续关系进入 `default` |
| `--requires` / `--compatible` / `--conflicts` | 开始一条关系；随后必须用 `--guid`、`--mapid` 或 `--filename` 指定唯一目标，可加 `--version`、`--location`、`--hash` | 例 `--requires --guid com.example.base --version ">=1.0"` | 不生成此条关系 |
| `--group <组名>` | 将这一条 `--requires --guid` 加入依赖组；组内任一成员满足即可 | 例 `--group solo_chop_speed` | 该规则独立判断 |
| `--install-by-default` | 将当前依赖组成员标为首选安装项，同组最多一项 | 必须同时给 `--group` | 不是首选项 |
| `--optional` | 将当前 `--requires` 标为可选；同组所有成员必须一致 | 布尔开关 | 依赖为必需 |
| `--json` | 单行 JSON，含 info 身份、关卡列表、内部路径及外部引用；只有显式给 `--mapid` 才输出该字段 | — | — |
| `--convert2lz4hc3 <路径>` | 独立将 LZMA UnityFS Bundle 转为 LZ4HC3 | 一个文件或文件夹；忽略其他参数和 `OC2_MAP_*` 环境变量 | 不给则执行原有读取/回读操作 |
| `--convert2lzma <路径>` | 独立将 LZ4 或任意 HC 等级的 UnityFS Bundle 转为 LZMA | 一个文件或文件夹；忽略其他参数和 `OC2_MAP_*` 环境变量 | 不给则执行原有读取/回读操作 |
| `--print <文件>` | 回读并校验 `<!-- oc2-map -->` 块，再按当前格式重新输出 | 一份 Release note 的 markdown 文件 | 报错退出（1）；与 `--info` / `--json` 互斥；存在转换参数时忽略本操作 |
| `--help` / `-h` | 打印完整说明 | — | — |

关系参数可以重复，也可以混用三种目标。每条关系必须显式写 `--guid`、`--mapid` 或 `--filename`；目标版本用 `--version`，当前地图版本覆盖用 `--relations-for`。地图 ID 和区间务必加引号，避免 shell 将 `>` 等字符当作重定向。

将当前地图的 `--mapid` 放在第一条关系参数之前。`--relations-for` 开始一个完整覆盖组，之后的关系都归该组；命中组后整体替换默认关系，不与默认组合并。每组至少要有一条规则。

退出码：`0` 成功；`1` 读取、解析或参数内容有误；`2` 参数形式错误。
stdout 只有结果（方便重定向），提示与警告都在 stderr。

## 关系：requires / compatible / conflicts

Release note 的 `<!-- oc2-map -->` 块中，每条默认规则单独写成 `[[relations.default.rules]]`。按当前地图包版本覆盖时，使用 `[[relations.by_version]]`，并在其下逐条写 `[[relations.by_version.rules]]`。每条规则必须显式写 `kind`。目标版本限制选填 `version`，文件目标不填版本。

`oc2-info` 输出单张地图的 Release note。写入地图源时给表头加 `maps.` 前缀，例如 `[[maps.relations.default.rules]]`。MOD 源加 `mods.` 前缀，例如 `[[mods.relations.by_version]]` 和 `[[mods.relations.by_version.rules]]`。

| `kind` | 目标不存在时 | 目标存在、版本在区间内 | 目标存在、版本不在区间内 |
|---|---|---|---|
| `requires` | **缺依赖** | 满足 | **缺依赖**（版本不符） |
| `compatible` | 不管 | 满足 | **不兼容 → 要求卸载** |
| `conflicts` | 不管 | **冲突 → 要求卸载** | 满足 |

所以「不许装某个插件」用 `conflicts` + `*`（任何版本都算冲突）；
「只有装了某插件才允许，且版本必须够」用 `requires`；
「装了就得是新版，旧版必须先卸」用 `compatible`。

### `[[relations.default.rules]]` 字段

没有关系就不写 `[[relations.default.rules]]`。每条关系按下表填写：

| 字段 | 必填？ | 填写规则 |
|---|---|---|
| `kind` | 必填 | `requires`、`compatible`、`conflicts`。`filename` 不支持 `compatible`。 |
| `guid` / `mapid` / `filename` | 三选一 | MOD 的插件 GUID、地图身份、精确文件名（含 DLL 或普通文件，不含路径或通配符）。GUID 不受 DLL 改名影响。 |
| `version` | 选填，仅 GUID / 地图 | 如 `">=1.0,<2.0"`。省略、`""` 或 `"*"` 不限版本。限定的是目标 MOD 或地图集的版本，不是当前地图的版本；文件名关系不写此字段。 |
| `location` | 选填 | 游戏相对目录字符串或非空数组，仅匹配直接父目录。GUID / 地图只在 `conflicts` 使用；`filename` 的 `requires` 和 `conflicts` 均可使用。省略时，GUID 冲突递归匹配 `BepInEx/plugins` 及所有子目录，文件名目标只查 `BepInEx/plugins` 本层，地图冲突不限目录。文件名作用域限于插件目录及其子目录，排除专用地图目录。 |
| `optional` | 选填，仅 `requires` | 布尔值；默认 `false`，设为 `true` 时缺失不会阻止安装。同组成员取值必须一致。 |
| `group` | 选填，仅 `requires` + `guid` | 非空依赖组名（区分大小写）；同一关系范围中的同组成员为备选方案。 |
| `install_by_default` | 选填，须显式写 `group` | 布尔值；默认 `false`。当需要为该组安装 MOD 时，标记管理器优先选择的安装项。同组最多一个 `true`。 |
| `prerelease` | 选填，仅 GUID / 地图 | `true` 仅匹配预发布，`false` 仅匹配正式版，省略不限制。地图声明可用于 `requires`，MOD 源的 `requires` 不接受此字段。 |

`mapid` 是数据源维护者明确分配的稳定字符串，不从作者、英文名、中文名、`uid`、`base_uid` 或仓库身份推导。目标源必须在地图条目或 `oc2-map` 块中显式声明同一个 `mapid`；未声明 ID 的地图仍可显示和安装，但不能满足 mapid 关系。匹配保留 ID 拼写并忽略 ASCII 大小写。字段名固定为 `mapid`，不使用 `map_id` 或 `modid`。

工具不会从 `info` 自动生成关系 ID。给当前地图登记 ID 时使用 `--mapid community.breakfast`；此时 `--json` 也会把这个显式值写入 JSON。关系目标通过 `--mapid` 选项指定，例如 `--requires --mapid community.base`。

`rules` 中仅 `filename` 目标可带 `hash`。`filepath` 仅用于 `file_conflicts`。

### PowerShell 示例

下面用 `oc2-info` 表示已加入 PATH 的 exe，也可以换成 `.\oc2-info.exe` 的实际路径。

```powershell
# 如果终端不是 UTF-8，先设置它，避免管道误读中文。
[Console]::OutputEncoding = [Text.UTF8Encoding]::new($false)

# mapid 由地图源维护者分配；先在当前地图上显式登记自己的 ID。
# 依赖的目标地图必须在其数据源中声明同一个 mapid。
oc2-info --info .\info_my_map --mapid example.maps.my `
    --conflicts --guid com.example.oldloader --version ">=4.0.0" `
      --location "BepInEx/plugins/Legacy" --location "BepInEx/plugins/OldMods" `
    --conflicts --mapid community.breakfast --version ">=1.0,<2.0" `
      --location "BepInEx/plugins/DIYLevel/levels" --location "BepInEx/plugins/Legacy/levels" `
    --conflicts --filename obsolete.json `
      --location "BepInEx/plugins/Legacy" --location "BepInEx/plugins/Cache"

# 依赖另一张地图和普通音乐文件（例如梨图的音乐包）；请替换为实际 mapid、文件名和目录。
oc2-info --info .\info_my_map `
    --requires --mapid community.music-map --version ">=1.0" `
    --requires --filename music.bundle --location "BepInEx/plugins/Music" `
    --compatible --guid com.example.extra --version ">=2.0"

# 同一地图的不同包版本使用完整覆盖组；命中 by_version 后不会继承 default。
oc2-info --info .\info_my_map --mapid example.maps.my `
    --requires --guid dev.gua.overcooked.diylevel --version ">=0.10.0" `
    --relations-for ">=1.0,<=2.0" `
    --requires --guid dev.gua.overcooked.diylevel --version ">=0.11.0,<0.12.0" `
    --relations-for ">2.0" `
    --requires --guid dev.gua.overcooked.diylevel --version ">=0.12.0"
```

地图的 `location` 填**地图集目录的直接父目录**（通常是框架的 `levels` 目录），不要填 ZIP、
`info` 文件或地图集目录本身。GUID 填 DLL 的直接父目录；`filename` 填文件的直接父目录。
列多个目录时，命中任意一个即可，不递归。

### 用多个 MOD 满足同一项依赖

例如地图需要单人切菜加速，两种 MOD 有不同的真实 GUID：一款未收录但玩家可能已手动安装，另一款已收录且适合作为首选。把两条 `requires` 加入同一个 `solo_chop_speed` 组，只在已收录的成员上标 `--install-by-default`：

```powershell
oc2-info --info .\info_my_map `
    --requires --guid com.example.solo.manual --group solo_chop_speed `
    --requires --guid com.example.solo.catalog --group solo_chop_speed --install-by-default
```

请把示例 GUID 换成实际值。任一已安装成员符合自己的 `--version` 条件就满足整组；未收录的 GUID 不会因此变成可下载的 MOD。两条规则不互相排斥，也不会变成两项都必须安装的独立依赖。

组名逐条显式填写；同组 GUID 不可重复（忽略大小写），`--optional` 要么每个成员都写，要么都不写。若此依赖组仅适用于部分地图包版本，在这两条规则前加 `--relations-for ">=2.0,<3.0"` 即可；写在其后的关系构成完整覆盖，不继承默认规则。同名依赖组在默认关系和不同覆盖组中独立校验。

`--print` 会校验并保留默认与逐版本关系中的 `group` 和 `install_by_default` 字段。识别依赖组需要支持地图依赖组的管理器；更新工具本身不会改变旧版管理器的行为。

### 文件关系常见问题：目录、更新与 SHA-256

**`location` 有多个目录，加了 `hash` 后怎么匹配？**

同一个文件须满足：文件名相同、直接位于 `location` 列出的**任意一个**目录中，以及（填了 `hash` 时）SHA-256 相同。不要求每个目录都有一份，也不递归找子目录。`filename` 关系不填 `location` 时只查 `BepInEx/plugins` 本层。

**文件名没变，但正常更新后哈希变了，还算匹配吗？**

写了 `hash` 就不再匹配，也不会回退为只比文件名。SHA-256 只能确认内容是否完全一致，不能判断新版是否兼容。按实际目的选择：

| 目的 | 写法 | 同名同目录文件更新后 |
|---|---|---|
| 像梨图一样依赖音乐文件，允许后续兼容版本 | `--requires --filename music.bundle`，按需加 `--location`，不写 `--hash` | 仍满足依赖 |
| 依赖一份内容必须完全一致的文件 | `--requires --filename music.bundle --hash <SHA-256>` | 哈希变了就不满足依赖 |
| 只排斥已知有问题的旧版文件 | `--conflicts --filename music.bundle --hash <SHA-256>` | 哈希变了就不触发这条冲突 |
| 只要指定位置有同名文件就冲突 | `--conflicts --filename music.bundle`，按需加 `--location`，不写 `--hash` | 仍触发冲突 |

**同名文件有多个旧版，每版的哈希不同，怎么一起排斥？**

每个哈希写一条 `--conflicts`。文件名和目录可以重复，任意一条命中就算冲突。例如，从仓库根目录运行：

```powershell
$hash1 = (Get-FileHash .\v1\music.bundle -Algorithm SHA256).Hash
$hash2 = (Get-FileHash .\v2\music.bundle -Algorithm SHA256).Hash

.\tools\oc2-info\target\release\oc2-info.exe --info .\info_my_map `
    --conflicts --filename music.bundle --location "BepInEx/plugins/Music" --hash $hash1 `
    --conflicts --filename music.bundle --location "BepInEx/plugins/Music" --hash $hash2
```

这样会输出两个 `[[relations.default.rules]]` 冲突段，任意一条命中就判定冲突。每条只接受一个 64 位十六进制 SHA-256，大小写均可，不能用逗号拼接。只想排斥这些旧版时，不要再加一条同范围、不带哈希的冲突规则，否则新版也会被判冲突。

在 CI 的 `OC2_MAP_RELATIONS` JSON 或 Release note 的 `[[relations.default.rules]]` 里也可逐条写 `hash`。不要给 GUID 或地图 ID 加 `hash`。安装端须使用支持此字段的管理器；只更新 exe 不会给旧管理器增加匹配能力。

### 按完整路径声明文件冲突

`file_conflicts` 与 `rules` 同层，默认组使用 `[[relations.default.file_conflicts]]`，版本组使用 `[[relations.by_version.file_conflicts]]`。每条填写 `filename` 和 `filepath`，可选 `hash`。只支持普通文件，排除 DLL 和专用地图目录。

```toml
[[relations.default.file_conflicts]]
filename = "common-old"
filepath = "BepInEx/plugins/Legacy/common-old"
hash = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef"
```

无哈希时按声明路径匹配。有哈希时先核验声明路径，再搜索摘要相同的普通文件，未找到时仍回退到声明路径和文件名。`OC2_MAP_CONFLICTS` 的路径对象使用相同语义。工具会将无哈希且路径末段可作为精确文件名的规则输出为等效的 `filename` 和 `location`。只想排斥某位置上内容完全相同的同名文件时，使用 `--filename ... --location ... --hash ...`。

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

用 `OC2_MAP_RELATIONS` 传入 JSON 数组（字段同 `[[relations.default.rules]]`，每个对象输出为一段），支持地图、精确文件名和 GUID：

```powershell
$env:OC2_MAP_RELATIONS = @'
[
  {"kind":"requires","mapid":"community.daxue","version":">=0.3.1"},
  {"kind":"requires","guid":"com.example.solo.manual","group":"solo_chop_speed"},
  {"kind":"requires","guid":"com.example.solo.catalog","group":"solo_chop_speed","install_by_default":true},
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

仅 CI JSON 接受 `{"GUID":{"min_version":"4.0.0","max_version":"4.9.0"}}`。写入 TOML 时合并为 `version = ">=4.0.0,<=4.9.0"`。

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
这种），各语一行；`note` 是它的单语言兜底。两者都不给时卡片显示
「此地图暂无说明」。`--note-file-<lang>` 从 UTF-8 文件读取对应语言，保留文件
内容的首尾空白和换行；同一语言同时传文件参数与文字参数时，以文件内容为准。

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
| `OC2_MAP_LATEST_VERSION` | 可选的地图包版本说明，可用 `--latest` 覆盖 |
| `OC2_MAP_REQUIRES` | 依赖的 JSON 对象：`{"GUID": "version 表达式"}` 或 `{"GUID": {…}}` |
| `OC2_MAP_COMPATIBLE` | 兼容关系，同上 |
| `OC2_MAP_CONFLICTS` | GUID 排斥关系，支持 `version` / `prerelease` / `location`，也支持文件名键及 `{ "filepath": "…", "hash": "…" }` |
| `OC2_MAP_RELATIONS` | 默认关系 JSON 数组，每项写 `kind` 和 `guid` / `mapid` / `filename` 三者之一；`requires` + `guid` 可写 `group`、`install_by_default` |

命令行优先于环境变量：同 `kind` 和目标的普通 GUID / 地图规则被替换；依赖组成员只覆盖同组同 GUID 的成员，不覆盖独立规则。统一的文件名规则只覆盖同 `kind`、同文件名和同目录的部分，其他目录保留。合并后的每个关系范围单独校验。`OC2_MAP_RELATIONS` 不声明逐版本覆盖；用 `--relations-for` 和相同的关系参数即可。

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
latest_info_version   = "2.1"
asset_versions        = [{ mapset_version = "2.1", info_version = "2.1" }]

[[relations.default.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"
-->
```

这张图用 `--asset-version 2.1 2.1` 登记，地图包与包内 info 都是 `2.1`。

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
asset_versions        = [
  { mapset_version = "0.3.1", info_version = "0.3.1" },
  { mapset_version = "0.3.2", info_version = "0.3.1" },
]

[[relations.default.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"

[[relations.default.rules]]
kind = "compatible"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0,<=0.11.9"

[[relations.default.rules]]
kind = "conflicts"
guid = "com.example.oldloader"
version = ">=4.0.0"

[[relations.default.rules]]
kind = "conflicts"
guid = "oc2.oc2diylevelruntimewloader"
version = ">=4.0.0"
prerelease = true
-->
```

`<!-- oc2-map` 与 `-->` 之间是 TOML。先写地图与资产字段，再写 `[[relations.default.rules]]`。同一个 GUID 的正式版与预发布条件可以拆成两段。

## 版本说明与版本表 `asset_versions`

`--latest 0.3.2` 写入 `latest_mapset_version = "0.3.2"`，也可通过 `OC2_MAP_LATEST_VERSION` 指定，命令行优先。两者都省略时不写该字段。`latest_info_version` 自动取自当前 `info`，即使不传 `--latest` 也会输出。`--json` 中它与 `version` 相同。`--print` 只保留已有字段。

这两个字段供作者核对。管理器忽略它们，仍按 `asset_versions` 的排列顺序判断最新版。`--latest` 不会添加或改写版本表。

每个 `--asset-version` 后依次写地图包版本 `mapset_version` 和对应包内的 `info_version`。包版本看发布附件，info 版本可对每份文件运行 `oc2-info --info .\info_x --json` 查看 `version`。两个值可以不同。

```powershell
oc2-info --info .\info_daxue --mapid community.daxue --latest 0.3.2 `
    --asset-version 0.3.1 0.3.1 `
    --asset-version 0.3.2 0.3.1
```

按发布顺序从旧到新提供完整列表，**最后一项最新**。工具按输入顺序写入，`--print` 也保留原序，不按数字大小排序。版本表会限定可下载的版本，替换旧块前请核对历史附件是否都已登记。省略参数时不生成版本表。

## 回读已有块（`--print`）

发布前想确认「手上这份 note 的块是对的」，或者想把别人的块统一成新语法：

```powershell
oc2-info --print .tmp\notes\daxue.md
```

工具只读原文件，仅输出校验并重排后的块。旧 TOML 字段、内联规则数组、未知字段、缺少必填字段、坏区间或 `~=` 都会以退出码 `1` 报错，工具不迁移旧声明。CI JSON 的写法保持不变。

### 不同地图版本需要不同依赖怎么办？

运行 `--relations-for` 开始一个地图包版本覆盖组，组中的关系整体替换默认关系。比如默认依赖 DIYLevel `>=0.10.0`，而 `>=1.0,<=2.0` 的地图包版本需要 `>=0.11.0,<0.12.0`：分别写默认规则和覆盖组。`--relations-for` 当前只通过命令行配置；CI 的 `OC2_MAP_RELATIONS` 仍然是独立 JSON 数组，用于默认关系。

```toml
[[relations.default.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.10.0"

[[relations.by_version]]
version = ">=1.0,<=2.0"

[[relations.by_version.rules]]
kind = "requires"
guid = "dev.gua.overcooked.diylevel"
version = ">=0.11.0,<0.12.0"
```

## BAT 脚本（Windows）

`oc2-info.bat` 是调用 exe 的包装：切到 UTF-8 代码页（否则中文输出是乱码）、
定位 exe、原样转发参数，结束时还原代码页。参数与 `--help` 完全一致：

```bat
oc2-info.bat --info "D:\daxue\info" --mapid community.daxue ^
    --asset "daxue_v${version}.zip" --asset-version 0.3.2 0.3.1 ^
    --requires --guid dev.gua.overcooked.diylevel --version ">=0.10.0"
```

三种关系一起写：

```bat
oc2-info.bat --info "D:\x\info" --mapid example.maps.x --asset "x_v${version}.zip" ^
    --requires   --guid dev.gua.overcooked.diylevel --version ">=0.10.0" ^
    --compatible --guid com.example.integration --version ">=2.0,<3.0" ^
    --conflicts  --guid com.example.oldloader --version ">=4.0.0" --location "BepInEx/plugins/Legacy" ^
    --conflicts  --mapid community.old-map --version "*" ^
    --conflicts --filename common-old --location "BepInEx/plugins/Legacy"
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
    --asset 'daxue_v${version}.zip' --asset-version 0.3.2 0.3.1 `
    --zh '胡闹达学' --zh-tw '胡鬧達學' --en 'GAODA' --ko 'GAODA' --ja 'GAODA' `
    --note-zh '共 2 张关卡。需要 DIYLevel 框架。' `
    --note-zh-tw '共 2 張關卡。需要 DIYLevel 框架。' `
    --note-en 'Two levels. Requires the DIYLevel framework.' `
    --note-ko '레벨 2개. DIYLevel 프레임워크가 필요합니다.' `
    --note-ja 'レベル 2 種。DIYLevel フレームワークが必要です。' `
    --requires --guid dev.gua.overcooked.diylevel --version ">=0.10.0"
```

`chan` 多一条 `--requires --guid oc2.oc2diylevelruntimewloader --version ">=3.10.2"`，`blni` 的作者是
空串（官方导出就是这样，别补）。把输出贴进发布正文即可：

```powershell
gh release create daxue -R CH3NGYZ/oc2 --title "胡闹达学" --notes-file .tmp\notes\daxue.md .tmp\qyq\daxue_v0.3.2.zip
```

正文第一段（更新说明）自己写，元数据块紧跟在空行之后 —— 块外的文字就是版本详情里
的「提交日志」。

## 当前状态

管理器**已经在解析**这段块：`maps.toml` 里 `mode = "release-tags"` 的地图源会读该
仓库全部 Release，逐个解析 note 里的块生成地图条目 —— 一个 tag 一张图，块里的
`asset` 可指定附件名模板，`asset_versions` 末项给出最新版。卡片说明取 `note_i18n`，块外
正文进版本详情的「提交日志」。没有块的 Release 会被跳过（普通更新说明可以和地图
混在同一个仓库里）。

管理器在 `src-tauri/src/map_note/relations.rs` 读取关系。工具复用 `src-tauri/src/version_range.rs`
校验版本区间，并通过 `src-tauri/src/relation_tables.rs` 校验关系表。`--print` 回读默认组和版本组内的 `rules` 与 `file_conflicts`，以及多语言子表、`level_names` 与 `asset_versions`，不修改原文件。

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

## FAQ

**重排时会改变最新版本吗？** `--print` 保留 `asset_versions` 的原始顺序，末项缺字段也不回填。未登记版本表时不会从 info 猜测包版本。

**如何区分当前地图和目标地图？** 在所有关系之前用 `--mapid community.mine` 登记当前地图。用 `--requires --mapid community.base --version ">=2"` 限制目标版本。每条规则只能选一个目标。

**为什么命中版本组后少了默认依赖？** `--relations-for` 按当前地图包版本选择完整覆盖组。仍需生效的依赖必须在组内再写一次，`OC2_MAP_RELATIONS` 提供的默认规则也一样。

## JSON 内置路径与元数据

`oc2-info --info "<info路径>" --json` 保留 `name` / `name_zh` / `author` / `version`，并输出 `uid` / `base_uid` / `levels`，以及以下字段。

- `mapid` 仅在显式传入当前地图的 `--mapid` 时输出。
- `bundle_path`：AssetBundle对象的m_AssetBundleName原值，例如`pear/info_pear`。
- `folder_name`：内置路径的目录部分，例如`pear`；`file_name`为`info_pear`。缺少声明时为null，不按本地目录猜测。
- `local_folder_name`：本次输入文件的父目录名，和内部声明分开。
- `string_paths`：不超过1MiB的ScriptableObject/AssetBundle对象中带斜杠的字符串，包含document/object_id/field/value。可能包含Unity工程资源路径，不代表运行时文件依赖。
- `external_references`：序列化文件原始外部引用表（document/file_id/path），通常是archive:/cab-…，不自动解析成本地文件夹。

普通声明和 `--json` 从磁盘按块读取包含序列化元数据的条目，并跳过独立的纹理和资源流。默认构建对 LZMA 使用与转换相同的流式解码，外部流再大也无需整包展开到内存。单个序列化条目仍有 128 MiB 上限。`--json` 输出单行 JSON。已用真实梨之盛宴 `info_pear` 验证 `bundle_path=pear/info_pear`、11 关、5 条外部引用和 1189 条字符串路径。


## UnityFS 双向转换：--convert2lz4hc3 / --convert2lzma

```powershell
# LZMA → LZ4HC3，适合管理器安装后处理或游戏目录
oc2-info --convert2lz4hc3 "D:\maps\pear\info_pear"

# LZ4、LZ4HC 或未压缩块 → LZMA，适合地图作者压缩发布包
oc2-info --convert2lzma "D:\maps\pear"

# 只执行所选转换；其他参数、帮助和 OC2_MAP_* 环境变量都会被忽略
oc2-info --info "不存在的文件" --json --convert2lzma "D:\maps" --print "不存在的说明.md"
```

两个转换参数互斥，参数后紧跟一个文件或文件夹路径。旧参数 `--convert` 现报改名提示，需改用 `--convert2lz4hc3`。转换先于其他参数、关系和环境变量解析；不会生成 JSON 或 Release 声明块。缺路径、空路径、重复参数或两个模式并用都退出 `2`。路径以 `-` 开头时请使用 `./文件名` 或绝对路径。

这是显式写操作。文件输入只处理自身；文件夹输入递归检查全部普通文件，包括无扩展名和隐藏文件。复用管理器的 UnityFS 头部、块表和解码实现；不跟随符号链接或目录联接，也不直接处理 ZIP。普通文件和不含目标压缩块的 Bundle 跳过，不重新编码、不写盘。反向转换会读取 LZ4、任意等级 LZ4HC 和未压缩数据块。场景 Bundle 无须包含地图集 info 对象。管理器下载/安装路径继续只在安装成功后把游戏目录内的 LZMA 转成 LZ4HC3；地图上传的本地重压本轮不变。

两端共用流式转换器。LZMA → LZ4HC3 按 128 KiB 解码并压成 HC3，若压缩后变大则保留原始块。LZ4/LZ4HC → LZMA 按块解码，流式编码成 UnityFS v6 的单 LZMA 数据块。输出会重新读取并检查内部目录、块范围和完整载荷 SHA-256；只有检查成功才允许替换。LZMA 数据块长度由 UnityFS 的 32 位字段限制，解码器内存上限为 128 MiB；单个 LZ4 输入块仍须完整驻留内存。反向转换通常会缩小发布文件，但实际比例取决于地图内容。

小工具在源文件同目录创建临时输出和备份，写入并 sync 后重新确认源未变化，再同目录原子替换并回读比较；回读失败尝试恢复备份，恢复失败保留备份并报告路径。损坏或不支持的文件保留原件，并继续处理目录中的其他文件。成功清理本次临时文件。转换期间不要让其他程序编辑同一文件；源目录需要写权限与足够的临时空间。

进度、跳过提示和最终汇总写 stderr，stdout 为空。汇总给出扫描文件数、转换数、普通文件跳过数、无需转换数、链接跳过数和失败数。全部转换/跳过成功退出 `0`；任一处理失败退出 `1`。只读构建（`--no-default-features`）拒绝转换并退出 `1`。首次执行需承担解码、编码和内容校验成本。

### 2026-11-12 独立转换验收

- 历史验收（2026-11-12）：`src/convert.rs` 负责参数优先级、递归扫描和汇总，`src/convert/replace.rs` 负责安全替换；`tests/convert_cli.rs` 调真实二进制验收。当时未改共享 `src-tauri` 源码。
- 工具目录执行 `cargo fmt -- --check`、`cargo check --locked`、`cargo build --release --locked` 通过；默认 `cargo test --locked` 为 64 单测 + 7 CLI 测试通过、3 个共享真实夹具测试默认忽略；`--no-default-features` 为 59 单测 + 2 CLI 测试通过、2 个默认忽略。CLI 覆盖混合递归、前/后块表、LZ4/HC/未压缩跳过且 mtime 不变、无扩展名/中文空格路径、无效其他操作/环境变量、缺参/重复、损坏/不支持布局后继续、只读文件、Windows 联接循环及只读构建拒绝转换。
- Release 实跑：原始梨地图 v11.0 ZIP 内的 LZMA `s_pear_1` 副本转换成功；真实 blni v2.1 info 原始为 LZ4，先保留原解码内容和目录重打包成单 LZMA 块再验证。独立 Python `lzma`/`lz4.block` 解码确认容器目录、元数据哈希、每个内部文件及完整数据的 SHA-256 前后一致；info JSON、正常声明块 TOML/`--print` 回读一致。原始 ZIP 和源 info SHA-256 未变。
- 历史目录实跑扫描 4 个文件、转换 1、跳过普通文件 2、跳过已转换 Bundle 1、失败 0；再次扫描转换 0，所有内容和 mtime 一致，无临时文件残留。单文件转换约 0.125 秒、目录转换约 0.033 秒、再次扫描约 0.022 秒，仅单次本地观察，不是性能基准。旧版纯 ASCII BAT 转发 `--convert <路径>` 退出 0。
- 证据：`.tmp/oc2-info-convert-20261112-087d0d57/results.json` 及同目录 stdout/stderr；较早验收失败源于旧样本已经是 LZ4/HC，没有把它计作 LZMA 转换通过。首次原生构建 MSVC 创建临时文件失败，本次用仓库 `.tmp/oc2-info-native-temp` 作为进程 `TEMP`/`TMP` 后通过；未修改系统环境变量。
- 未验 Unity 游戏加载、macOS、CI、强杀/断电恢复；不支持的转换布局保持报错并保留原文件。
