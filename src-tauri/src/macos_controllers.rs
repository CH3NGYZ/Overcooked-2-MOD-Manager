use serde::{Deserialize, Serialize};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const GAME_ASSEMBLY: &str = "Overcooked2.app/Contents/Resources/Data/Managed/Assembly-CSharp.dll";
const PLUGIN_PATH: &str = "BepInEx/plugins/OC2ModManager.MacControllers";
const MANAGED_NAME: &str = "OC2MacControllers.dll";
const NATIVE_NAME: &str = "libOC2GCPad.dylib";
const MARKER_NAME: &str = ".oc2modmanager";
const MARKER: &[u8] = b"OC2 Mod Manager macOS controllers\n";
const PAYLOAD: [(&str, &[u8]); 2] = [
    (
        MANAGED_NAME,
        include_bytes!("../../macos-controller/payload/OC2MacControllers.dll"),
    ),
    (
        NATIVE_NAME,
        include_bytes!("../../macos-controller/payload/libOC2GCPad.dylib"),
    ),
];

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Layout {
    Stock,
    Switch,
}

impl Layout {
    fn bytes(self) -> &'static [u8] {
        match self {
            Self::Stock => b"stock\n",
            Self::Switch => b"switch\n",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Installation {
    Missing,
    Installed,
    Incomplete,
    Conflict,
}

#[derive(Debug, Serialize)]
pub(crate) struct Status {
    installation: Installation,
    layout: Layout,
    legacy_patch: bool,
    framework_installed: bool,
}

fn plugin_path(game: &Path) -> Result<PathBuf, String> {
    let path = Path::new(PLUGIN_PATH);
    let parent = crate::game::safe_game_path(game, "BepInEx/plugins")?;
    Ok(parent.join(path.file_name().expect("plugin path has a filename")))
}

// The dedicated Settings controls own both the enabled DLL and its disabled variant.
pub(crate) fn is_settings_plugin(game_relative_dll: &str) -> bool {
    game_relative_dll.eq_ignore_ascii_case(concat!(
        "BepInEx/plugins/OC2ModManager.MacControllers/",
        "OC2MacControllers.dll"
    ))
}

fn stage_outside_plugins(game: &Path) -> Result<tempfile::TempDir, String> {
    let framework = crate::game::safe_game_path(game, "BepInEx")?;
    tempfile::tempdir_in(framework).map_err(|error| error.to_string())
}

fn has_bytes(path: &Path, expected: &[u8]) -> bool {
    fs::read(path).is_ok_and(|bytes| bytes == expected)
}

fn installation(path: &Path) -> Result<Installation, String> {
    let entry = match fs::symlink_metadata(path) {
        Ok(entry) => entry,
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(Installation::Missing),
        Err(error) => return Err(error.to_string()),
    };
    if !entry.is_dir() || !has_bytes(&path.join(MARKER_NAME), MARKER) {
        return Ok(Installation::Conflict);
    }
    if PAYLOAD
        .iter()
        .all(|(file, bytes)| has_bytes(&path.join(file), bytes))
    {
        Ok(Installation::Installed)
    } else {
        Ok(Installation::Incomplete)
    }
}

pub(crate) fn status(game: &Path) -> Result<Status, String> {
    let assembly = crate::game::safe_game_path(game, GAME_ASSEMBLY)?;
    let bytes =
        fs::read(assembly).map_err(|_| "settings.macControllersGameAssembly".to_string())?;
    let legacy_ref = b"\0OC2MacPads\0";
    let legacy_patch = bytes
        .windows(legacy_ref.len())
        .any(|window| window == legacy_ref);

    let path = plugin_path(game)?;
    let installation = installation(&path)?;
    let layout = if installation == Installation::Installed
        && fs::read_to_string(path.join("layout")).is_ok_and(|value| value.trim() == "switch")
    {
        Layout::Switch
    } else {
        Layout::Stock
    };

    Ok(Status {
        installation,
        layout,
        legacy_patch,
        framework_installed: crate::bepinex::core_dir(game).join("BepInEx.dll").is_file(),
    })
}

pub(crate) fn install(game: &Path) -> Result<Status, String> {
    let current = status(game)?;
    if current.legacy_patch {
        return Err("settings.macControllersLegacy".into());
    }
    if !current.framework_installed {
        return Err("settings.macControllersFramework".into());
    }
    match current.installation {
        Installation::Installed => return Ok(current),
        Installation::Missing => {}
        Installation::Incomplete => return Err("settings.macControllersIncomplete".into()),
        Installation::Conflict => return Err("settings.macControllersConflict".into()),
    }

    let path = plugin_path(game)?;
    let parent = path.parent().expect("plugin path has a parent");
    fs::create_dir_all(parent).map_err(|error| error.to_string())?;
    let stage = stage_outside_plugins(game)?;
    let staged = stage.path().join("plugin");
    fs::create_dir(&staged).map_err(|error| error.to_string())?;
    for (name, bytes) in PAYLOAD {
        fs::write(staged.join(name), bytes).map_err(|error| error.to_string())?;
    }
    fs::write(staged.join("layout"), Layout::Switch.bytes()).map_err(|error| error.to_string())?;
    fs::write(staged.join(MARKER_NAME), MARKER).map_err(|error| error.to_string())?;
    fs::rename(&staged, &path).map_err(|error| error.to_string())?;
    status(game)
}

pub(crate) fn uninstall(game: &Path) -> Result<Status, String> {
    let current = status(game)?;
    match current.installation {
        Installation::Missing => return Ok(current),
        Installation::Conflict => return Err("settings.macControllersConflict".into()),
        Installation::Installed | Installation::Incomplete => {}
    }
    let path = plugin_path(game)?;
    let stage = stage_outside_plugins(game)?;
    fs::rename(&path, stage.path().join("plugin")).map_err(|error| error.to_string())?;
    status(game)
}

pub(crate) fn set_layout(game: &Path, layout: Layout) -> Result<Status, String> {
    let current = status(game)?;
    if current.legacy_patch {
        return Err("settings.macControllersLegacy".into());
    }
    if current.installation != Installation::Installed {
        return Err("settings.macControllersNotInstalled".into());
    }
    let path = plugin_path(game)?;
    let mut staged = tempfile::NamedTempFile::new_in(&path).map_err(|error| error.to_string())?;
    staged
        .write_all(layout.bytes())
        .map_err(|error| error.to_string())?;
    staged
        .persist(path.join("layout"))
        .map_err(|error| error.to_string())?;
    status(game)
}

#[cfg(test)]
mod tests;
