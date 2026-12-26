<div align="center">

<img src="src/assets/app-icon.png" width="104" height="104" alt="OC2ModHub 图标" />

# OC2ModHub

《**胡闹厨房 2**》桌面模组管理器。<br />
安装 MOD、探索自制地图、搭配厨师，在同一个界面管理你的厨房。

**[English](README.md)** · **简体中文**

[![最新版本](https://img.shields.io/github/v/release/CH3NGYZ/Overcooked-2-MOD-Manager?label=下载&color=E6A23C)](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/latest)
[![下载次数](https://img.shields.io/github/downloads/CH3NGYZ/Overcooked-2-MOD-Manager/total?label=下载次数&color=409EFF)](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases)

**[官方网站](https://oc2modmanager.ch3ng.top/)** · **[下载管理器](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/latest)** · **[更新日志](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases)** · **[问题反馈](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/issues)**

</div>

![](<assets/readme/mods-zh-CN.webp>)
[查看原图](<assets/readme/mods-zh-CN.webp>)

## 下载与开始使用

| 平台 | 可用版本 |
| --- | --- |
| Windows | x64 |
| macOS | Apple 芯片 · Intel |

1. 从官方网站或 GitHub 最新版本页面下载适合电脑的管理器。
2. 打开管理器，在「设置」中确认《胡闹厨房 2》的游戏目录。macOS 用户可按实际安装选择原生游戏或 CrossOver 版本。
3. 配置加载 MOD 所需的 **BepInEx**，以及游玩自制地图所需的 **DIYLevel**，随后从安装页面浏览内容，或拖入本地安装包。

内置引导教程会介绍主要页面。「工具」中可以重播教程，也可以按章节单独查看。

## MOD 与自制地图

| 功能 | 可以做什么 |
| --- | --- |
| 总览 | 查看 BepInEx、DIYLevel、在线内容与本地安装状态，直接定位需要处理的项目。 |
| 框架管理 | 在框架管理面板中安装、启用、停用、重装、备份和恢复 BepInEx 与 DIYLevel。 |
| MOD 浏览 | 按仓库源和社区仓库浏览 MOD，搜索、筛选条目，阅读项目介绍，查看版本与附件。 |
| MOD 安装 | 安装在线版本，或导入本地 ZIP、DLL；选择版本、更新或重装已有 MOD。 |
| 本地 MOD | 搜索、筛选、单项或批量启停，查看元数据与状态，编辑支持的配置文件，查看日志并打开文件位置。 |
| 地图下载 | 按源和分类浏览地图集，搜索地图、查看可用版本，并连同所需依赖一起下载。 |
| 地图管理 | 导入 ZIP 地图合集，更新、重装、单项或批量启停，查看随包插件，整理嵌套的关卡集目录。 |
| 依赖与冲突 | 应用前查看完整变更方案，包含版本要求、冲突、受影响的 MOD/地图和文件变化。符合条件的历史安装清单可逐份勾选，并经二次确认后覆盖。 |
| 关卡预览 | 浏览地图集中的关卡，查看可读取的缩略图、食材、菜谱与烹饪步骤，将排版后的关卡预览复制为图片。 |
| 资源优化 | 后台转换支持的 UnityFS 地图和公共资源，查看进度，清理前核对错放的公共资源。 |

## 个性化与地图创作

| 功能 | 可以做什么 |
| --- | --- |
| 多彩名 | 逐字设置颜色和字号、预览效果、复制富文本、复用历史名字，并推送给正在运行且兼容的多彩名字 MOD。 |
| 暖暖设置 | 预览原生和自定义厨师、启停、排序、设置默认厨师、搭配帽子、多选、撤销及设置大厅切换厨师。厨房暖暖 2.4.0 及以上支持游戏运行中保存。 |
| 地图发布 | 准备地图 ZIP，编辑地图集信息与逐版本依赖，在已有 GitHub 或 GitCode 仓库中管理 Release 和 ZIP 附件。入口位于「工具 → 地图发布」。 |
| 外观与语言 | 切换浅色、深色或跟随系统，选择主题色与界面缩放，支持 12 种界面语言。 |
| 游戏设置 | 选择或检测游戏目录，配置启动行为，为选定的游戏安装管理框架。 |

多彩名、暖暖设置和自制地图需要对应的游戏 MOD；管理器提供编辑和管理入口。

## 维护与设置

| 功能 | 可以做什么 |
| --- | --- |
| 回收站 | 查看管理器回收的内容，还原符合条件的项目或永久删除，并在设置中选择删除行为。 |
| 自制图维护 | 从「工具 → 自制图维护」使用一键修复和自制图存档备份。 |
| 源与下载 | 管理 MOD/地图源，导入、导出支持的源设置，配置 API 凭据、下载超时、网络访问和处理并发。 |
| 管理器更新 | 检查更新、后台下载、阅读更新日志，并选择安装时间。 |
| 日志与诊断 | 查看后端、前端和崩溃日志，查看 MOD 日志，打开开发者工具协助排查。 |
| 数据与缓存 | 打开或迁移管理器数据目录，清理仓库头像、地图、厨师缓存，重置配置及恢复默认窗口布局。 |
| 帮助与反馈 | 按需查看教程，在工具页找到反馈渠道或支持开发。 |

## 界面预览

以下是 **2.6.9** 在 Windows 上的 [GPUI 原生界面](src-gpui/README.md#window-previews)。内容来自内置仓库源，可用条目、版本和下载量会随地区和时间变化。

| 按来源和分类浏览 MOD | 地图安装（浅色主题） |
| --- | --- |
| ![](<assets/readme/groups-zh-CN.webp>) | ![](<assets/readme/maps-zh-CN.webp>) |
| [查看原图](<assets/readme/groups-zh-CN.webp>) | [查看原图](<assets/readme/maps-zh-CN.webp>) |

| MOD 依赖与冲突 | 地图依赖与更新日志 |
| --- | --- |
| ![](<assets/readme/dependencies-zh-CN.webp>) | ![](<assets/readme/map-release-zh-CN.webp>) |
| [查看原图](<assets/readme/dependencies-zh-CN.webp>) | [查看原图](<assets/readme/map-release-zh-CN.webp>) |

## 从源码运行

[Cargo 工作区](Cargo.toml) 包含两个并列的目录。默认桌面界面在 [src-gpui](src-gpui/)，管理器宿主在 [src-tauri](src-tauri/)。[原生界面开发指南](src-gpui/README.md) 介绍了 Windows 和 macOS 的环境配置、完整程序启动方式与离线交互预览。

## 仓库源与反馈

仓库源格式和可复制示例见资源仓库的配置指南。 [仓库源配置指南](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager-Repos#配置示例)

反馈问题时，请附上管理器版本、操作系统、复现步骤，以及「工具」中的相关日志。 [提交问题](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/issues)
