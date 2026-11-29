#!/bin/bash
# Usage: ./macos-controller/build.sh GAME_ROOT [OUTPUT_DIRECTORY]
set -euo pipefail

if [[ $# -lt 1 || $# -gt 2 ]]; then
    echo 'Usage: ./macos-controller/build.sh GAME_ROOT [OUTPUT_DIRECTORY]' >&2
    exit 2
fi

source_dir="$(cd "$(dirname "$0")" && pwd)"
game_root="$(cd "$1" && pwd)"
output="${2:-$source_dir/payload}"
managed="$game_root/Overcooked2.app/Contents/Resources/Data/Managed"
core="$game_root/BepInEx/core"
dotnet="${DOTNET:-dotnet}"
game_assembly="${OC2_ORIGINAL_ASSEMBLY:-$managed/Assembly-CSharp.dll}"
if LC_ALL=C grep -aq OC2MacPads "$game_assembly"; then
    echo 'Supply the original game Assembly-CSharp.dll via OC2_ORIGINAL_ASSEMBLY.' >&2
    exit 1
fi

sdk_line="$("$dotnet" --list-sdks | tail -1)"
sdk_version="${sdk_line%% *}"
sdk_root="${sdk_line#*[}"
sdk_root="${sdk_root%]}"
compiler="$sdk_root/$sdk_version/Roslyn/bincore/csc.dll"
stage="$(mktemp -d)"
trap 'rm -rf "$stage"' EXIT

clang -arch x86_64 -mmacosx-version-min=10.13 -dynamiclib -fno-objc-arc -O2 \
    -framework Foundation -framework GameController -Wl,-install_name,@rpath/libOC2GCPad.dylib \
    -o "$stage/libOC2GCPad.dylib" "$source_dir/oc2gcpad.m"
codesign --force --sign - "$stage/libOC2GCPad.dylib"

refs=()
for lib in mscorlib System System.Core UnityEngine UnityEngine.CoreModule; do
    refs+=("-r:$managed/$lib.dll")
done
"$dotnet" exec "$compiler" -nologo -noconfig -nostdlib -target:library -optimize+ \
    -debug- -deterministic -langversion:7.3 -nowarn:1701,1702 \
    "${refs[@]}" "-r:$core/BepInEx.dll" "-r:$core/0Harmony.dll" "-r:$game_assembly" \
    "-out:$stage/OC2MacControllers.dll" \
    "$source_dir/DeviceManager.cs" "$source_dir/GameplayLayout.cs" "$source_dir/Native.cs" "$source_dir/Plugin.cs"

# Run the layout checks against the same game metadata used to compile the plugin.
"$dotnet" exec "$compiler" -nologo -noconfig -nostdlib -target:exe -langversion:7.3 \
    "${refs[@]}" "-r:$game_assembly" "-out:$stage/LayoutChecks.dll" \
    "$source_dir/GameplayLayout.cs" "$source_dir/tests/LayoutChecks.cs"
cp "$game_assembly" "$stage/Assembly-CSharp.dll"
runtime_version="$("$dotnet" --list-runtimes | awk '$1 == "Microsoft.NETCore.App" { version = $2 } END { print version }')"
printf '{"runtimeOptions":{"framework":{"name":"Microsoft.NETCore.App","version":"%s"}}}\n' \
    "$runtime_version" > "$stage/LayoutChecks.runtimeconfig.json"
"$dotnet" "$stage/LayoutChecks.dll"

mkdir -p "$output"
cp "$stage/OC2MacControllers.dll" "$stage/libOC2GCPad.dylib" "$output/"
