# OC2 MOD Manager

《胡闹厨房 2》桌面模组管理器，支持 Windows 和 macOS。可以安装和更新 BepInEx、MOD 与 DIYLevel 自制地图，并在同一个界面管理已安装内容。

## 下载

- [官方网站](https://oc2modmanager.ch3ng.top/)
- [GitHub 最新版本与更新日志](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/latest)

## 主要功能

- 从仓库源浏览 MOD 和自制地图，也可拖入本地 ZIP 安装。
- 更新、重装、启用或停用已安装内容。处理依赖和冲突时，先查看整套变更，再确认应用。
- 从总览定位需要处理的 MOD 或地图。回收站可恢复由管理器回收的内容。
- 在「工具 → 自制图维护」使用一键修复和自制图存档备份。

## MOD 换仓与地区切换

官方源中的 MOD 迁到新仓后，刷新 MOD 源即可查看可用更新。符合续接条件时，确认更新或重装即可接管旧安装清单。

支持地区换仓的构建会根据设置选择 DIYLevel Web 前置的发布仓。中国大陆使用 Gitee，国际使用 GitHub。两端通过相同的插件 GUID 识别为同一个 MOD。切换地区后，选择同一版本并确认换仓。包内文件与本地安装一致时，管理器只更新清单归属，保留已装文件和启停状态。这项改动晚于公开版 2.5.8。

仓库源设置方法与可复制示例见资源仓库。 [仓库源配置指南](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager-Repos#配置示例)
