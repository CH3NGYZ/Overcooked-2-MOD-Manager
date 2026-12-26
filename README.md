<div align="center">

<img src="src/assets/app-icon.png" width="104" height="104" alt="OC2ModHub icon" />

# OC2ModHub

A desktop companion for **Overcooked! 2**.<br />
Install MODs, explore custom maps, customize your chefs, and keep your setup organized.

**English** · **[简体中文](README.zh-CN.md)**

[![Latest release](https://img.shields.io/github/v/release/CH3NGYZ/Overcooked-2-MOD-Manager?label=Download&color=E6A23C)](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/CH3NGYZ/Overcooked-2-MOD-Manager/total?color=409EFF)](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases)

**[Website](https://oc2modmanager.ch3ng.top/)** · **[Download](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases/latest)** · **[Release notes](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/releases)** · **[Report an issue](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/issues)**

</div>

![](<assets/readme/mods-en.webp>)
[查看原图](<assets/readme/mods-en.webp>)

## Download & get started

| Platform | Available builds |
| --- | --- |
| Windows | x64 |
| macOS | Apple silicon · Intel |

1. Download the build for your computer from the website or the latest GitHub release.
2. Open the manager and confirm your Overcooked! 2 game directory in **Settings**. On macOS, select the native game or your CrossOver installation as appropriate.
3. Set up **BepInEx** for MODs and **DIYLevel** for custom maps, then browse the install pages or drag in a local package.

The built-in guided tour introduces the main pages. You can replay the tour or open individual chapters from **Tools**.

## MODs & custom maps

| Feature | What you can do |
| --- | --- |
| Overview | Check BepInEx, DIYLevel, online catalogs, and installed content at a glance. Jump directly to items that need attention. |
| Framework management | Install, enable, disable, reinstall, back up, and restore BepInEx and DIYLevel through their management panels. |
| MOD discovery | Browse repository sources and community repositories, search and filter entries, read project descriptions, and inspect releases and their assets. |
| MOD installation | Install online releases or import local ZIP/DLL files. Choose a version, update, or reinstall an existing MOD. |
| Installed MODs | Search and filter local MODs, toggle individual items or groups, inspect metadata and status, edit supported configuration files, view logs, and open file locations. |
| Map discovery | Browse source categories, search custom map collections, inspect available versions, and download collections with their required dependencies. |
| Local maps | Import ZIP collections, update or reinstall maps, enable or disable collections individually or in bulk, inspect bundled plugins, and organize nested collection folders. |
| Dependencies & conflicts | Review the complete change plan before applying it, including required versions, conflicts, affected MODs/maps, and file changes. Eligible historical installation records can be selected for replacement with a second confirmation. |
| Level previews | Browse a collection's levels, view available thumbnails, ingredients, recipes, and cooking steps, and copy a formatted level preview as an image. |
| Resource optimization | Convert supported UnityFS map and shared resources in the background, track progress, and review misplaced shared resources before cleanup. |

## Make it yours

| Feature | What you can do |
| --- | --- |
| Colorful names | Style individual characters with colors and sizes, preview the result, copy rich-text output, reuse name history, and send it to a compatible running Colorful Name MOD. |
| DIYChef Settings | Preview native and custom chefs, enable or disable them, reorder the lineup, choose a default, pair hats, use multi-selection, undo changes, and configure lobby chef switching. DIYChef 2.4.0 or later supports saving while the game is running. |
| Map publishing | Prepare map ZIPs, edit collection information and version-specific dependencies, and manage releases and ZIP assets in an existing GitHub or GitCode repository. Open **Tools → Map publishing** to begin. |
| Appearance & language | Choose light, dark, or system appearance, an accent color, and interface zoom. The interface supports 12 languages. |
| Game setup | Select or detect the game directory, configure launch behavior, and manage the framework setup for the selected installation. |

Colorful names, DIYChef customization, and custom maps use their corresponding game MODs. The manager provides the editing and management interface.

## Maintenance & settings

| Feature | What you can do |
| --- | --- |
| Recycle bin | Inspect content recycled by the manager, restore eligible items, or remove them permanently. Configure deletion behavior in Settings. |
| Custom-map maintenance | Run one-click repair and back up custom-map saves from **Tools → Custom map maintenance**. |
| Sources & downloads | Manage MOD/map sources, import or export supported source settings, configure API credentials, download timeouts, network access, and processing concurrency. |
| Manager updates | Check for updates, download in the background, read the changelog, and choose when to install. |
| Logs & diagnostics | View backend, frontend, and crash logs, inspect MOD logs, and open developer tools for troubleshooting. |
| Data & caches | Open or migrate the manager data directory, clear repository-avatar/map/chef caches, reset configuration, and restore the default window layout. |
| Help & feedback | Revisit tutorials, find feedback channels, and support development from the Tools page. |

## Screenshots

These screenshots show the [GPUI interface](src-gpui/README.md#window-previews) in **2.6.9** on Windows. The catalogs use public repository data. Available titles, versions and download counts vary by region and over time.

| MODs by source and category | Custom maps in light mode |
| --- | --- |
| ![](<assets/readme/groups-en.webp>) | ![](<assets/readme/maps-en.webp>) |
| [查看原图](<assets/readme/groups-en.webp>) | [查看原图](<assets/readme/maps-en.webp>) |

| MOD dependencies and conflicts | Map requirements and release notes |
| --- | --- |
| ![](<assets/readme/dependencies-en.webp>) | ![](<assets/readme/map-release-en.webp>) |
| [查看原图](<assets/readme/dependencies-en.webp>) | [查看原图](<assets/readme/map-release-en.webp>) |

## Building the desktop app

The [Cargo workspace](Cargo.toml) builds the GPUI interface in [src-gpui](src-gpui/) and the manager host in [src-tauri](src-tauri/). The [native development guide](src-gpui/README.md) covers Windows and macOS setup, running the full application and trying the interface offline.

## Sources & feedback

For repository-source syntax and copyable examples, see the resource repository's configuration guide. [Source configuration guide](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager-Repos#配置示例)

When reporting a problem, include your manager version, operating system, reproduction steps, and relevant logs from **Tools**. [Open an issue](https://github.com/CH3NGYZ/Overcooked-2-MOD-Manager/issues)
