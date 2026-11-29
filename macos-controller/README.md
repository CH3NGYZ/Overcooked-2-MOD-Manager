# macOS controller support

On the native macOS version of Overcooked! 2, open Settings → macOS controllers to install or remove the BepInEx plugin. Pair your DualSense or Xbox Series controller in macOS before starting the game. The plugin runs when the game is launched with mods. Select Original to keep the game's bindings, or Switch to use the following layout for a whole controller.

| Position | Action | DualSense | Xbox Series |
| --- | --- | --- | --- |
| Bottom | Dash | × | A |
| Right | Pick up / drop | ○ | B |
| Top | Chop / throw | △ | Y |
| Left | Emotes | □ | X |

If an older controller patch modified the game's Assembly-CSharp.dll, first restore the matching original game DLL. Verify game files through Steam if a matching backup is unavailable. The installer only writes its own directory under BepInEx/plugins.

## Rebuilding

Use macOS with the Xcode Command Line Tools, a .NET SDK, and a native game installation with BepInEx 5. The native library targets x86_64 because the game runs as an Intel process, including on Apple Silicon. To regenerate the two embedded artifacts and run the layout checks:

```sh
./macos-controller/build.sh "/path/to/Overcooked! 2"
```

For an installation with the legacy disk patch, set `OC2_ORIGINAL_ASSEMBLY` to the path to a clean Assembly-CSharp.dll from the same game version. The build links against the local game and BepInEx assemblies. The payload contains the controller plugin and native bridge.
