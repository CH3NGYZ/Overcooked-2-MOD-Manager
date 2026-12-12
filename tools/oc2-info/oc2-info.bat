@echo off
setlocal EnableExtensions

rem ===========================================================================
rem  oc2-info.bat -- wrapper around oc2-info.exe (sample + daily use)
rem
rem  Why this file is ASCII-only:
rem    cmd.exe mis-parses .bat files that contain non-ASCII bytes: it tracks
rem    file offsets in bytes but decodes them with the active code page, so a
rem    UTF-8 Chinese comment shifts every following line and cmd starts
rem    reporting garbage commands. Keeping this file ASCII makes it immune to
rem    the console code page; all Chinese text comes from the exe (which is
rem    UTF-8 and runs after `chcp 65001` below) and from README.md.
rem
rem  What this script does: switch the console to UTF-8, locate the exe,
rem  forward every argument unchanged, restore the previous code page.
rem
rem  Parameters (identical to `oc2-info.bat --help`, which prints the full
rem  Chinese help):
rem
rem    --info <path>              required. the `info` file extracted from a map ZIP
rem    --zh / --zh-tw / --en /    display names (zh-CN / zh-TW / en / ko / ja).
rem      --ko / --ja              omitted values fall back to the names inside `info`
rem    --asset <template>         asset name template, must contain ${version}
rem                               e.g. --asset "daxue_v${version}.zip"
rem    --latest <version>         version of the map PACKAGE (the Release), declared
rem                               by the author; the block stores it as
rem                               latest_mapset_version (old key latest_version is
rem                               still read). omit it and the manager picks the
rem                               max from the asset names
rem    --requires / --compatible <GUID or map ID> [range]
rem    --conflicts <GUID or map ID> [range [directory...]]
rem    --requires / --conflicts filename:<file> [directory...]
rem    Map IDs have the form author, English name, Chinese name joined by pipes.
rem    Quote map IDs and ranges. Use "*" before directories to match any version.
rem    Directories match only the direct parent; repeat to accept several.
rem    --relations-for <range>     version-scoped relations: every --requires /
rem                               --compatible / --conflicts
rem                               belongs to this group (until the next
rem                               --relations-for). must not be "*" or empty,
rem                               and each group needs at least one relation
rem    --print <note file>        read back an existing <!-- oc2-map --> block,
rem                               validate it and print it again (read-only)
rem    --json                     print info metadata and paths (one JSON line)
rem    --convert <path>           convert one file or recursively scan a folder;
rem                               LZMA to LZ4HC3, ignoring all other operations
rem    --help                     full help
rem
rem  Besides latest_mapset_version every block carries latest_info_version: the
rem  version stored inside the `info` file, written by the tool itself (no flag,
rem  no env var). The two normally match; when the pack version was bumped but the
rem  author forgot to edit `info`, the manager compares the installed info version
rem  against latest_info_version and stops offering a phantom update.
rem
rem  Range syntax is a pip-style version spec (ALWAYS quote it, otherwise
rem  cmd treats > as a redirect); a comma means AND:
rem    ">=0.10.0"        lower bound (inclusive)
rem    ">0.10.0"         lower bound (exclusive)
rem    "<=2.0"           upper bound (inclusive)
rem    "<2.0"            upper bound (exclusive)
rem    ">=1.0,<2.0"      both bounds (recommended)
rem    "==1.2.3"         exact version ("=1.2.3" is accepted too)
rem    "!=1.2.3"         exclude that version
rem    "*"               any version (in conflicts: "installed at all is a conflict")
rem  "~=" is not supported: write explicit bounds such as ">=1.0,<2.0".
rem
rem  Example (one tag = one command; paste the block into that Release note):
rem
rem    oc2-info.bat --info "D:\daxue\info" ^
rem        --asset "daxue_v${version}.zip" --latest 0.3.2 ^
rem        --requires dev.gua.overcooked.diylevel ">=0.10.0"
rem
rem  Mix relation kinds and target types (run these commands in cmd.exe):
rem
rem    oc2-info.bat --info "D:\x\info" --asset "x_v${version}.zip" ^
rem        --requires   dev.gua.overcooked.diylevel ">=0.10.0" ^
rem        --compatible dev.gua.overcooked.diylevel ">=0.10.0,<=0.11.9" ^
rem        --conflicts  com.example.oldloader      ">=4.0.0" ^
rem        --conflicts  "author|old map|" "*" ^
rem        --conflicts  filename:common-old "BepInEx/plugins/Legacy"
rem
rem  Version-scoped relations (a map that changed its dependency floor):
rem
rem    oc2-info.bat --info "D:\daxue\info" --asset "daxue_v${version}.zip" ^
rem        --latest 0.3.2 --requires dev.gua.overcooked.diylevel ">=0.10.0" ^
rem        --relations-for ">=0.4.0" ^
rem        --requires dev.gua.overcooked.diylevel ">=0.12.0"
rem
rem  The same thing from a CI environment variable (JSON array or single
rem  object; values are ranges or objects, exactly like OC2_MAP_REQUIRES):
rem
rem    OC2_MAP_RELEASE_RELATIONS=[{"version":">=0.4.0","requires":{"a.b":">=0.12.0"}}]
rem
rem  Env groups come before --relations-for groups, and two groups may not use
rem  the same version range. A range of "*" or an empty one is rejected: the
rem  manager drops such an override table, so it would silently do nothing.
rem
rem  Advanced fields (prerelease / optional) cannot be expressed by flags;
rem  use the JSON environment variables instead (set them in PowerShell, where
rem  quoting JSON is sane):
rem
rem    $env:OC2_MAP_CONFLICTS = '{"x.y":{"version":">=4.0.0","prerelease":true}}'
rem  The legacy form {"min_version":"4.0.0","max_version":"4.9.0"} is still
rem  accepted and folded into version = ">=4.0.0,<=4.9.0". Then run as usual:
rem    .\oc2-info.bat --info "D:\x\info"
rem
rem  Environment variables (all optional, empty string = not set):
rem    OC2_MAP_NAME_I18N_ZH_CN / _ZH_TW / _EN / _KO / _JA
rem    OC2_MAP_ASSET
rem    OC2_MAP_LATEST_VERSION        (same as --latest: the mapset version)
rem    OC2_MAP_REQUIRES / OC2_MAP_COMPATIBLE / OC2_MAP_CONFLICTS (legacy)
rem    OC2_MAP_RELATIONS             unified relationship rows (JSON array)
rem    OC2_MAP_RELEASE_RELATIONS     version-scoped relation groups (JSON array)
rem  A flag always wins over the same-named environment value.
rem
rem  Exe lookup order: %OC2_INFO_EXE%, then
rem  <repo>\.tmp\oc2-info-target\release\oc2-info.exe, then this folder.
rem ===========================================================================

rem Remember the current code page, switch to UTF-8 so the exe's Chinese output
rem is readable, and restore it at the end (do not leak the change into the
rem caller's console).
for /f "tokens=2 delims=:." %%c in ('chcp') do set "OC2_INFO_OLD_CP=%%c"
chcp 65001 >nul

if defined OC2_INFO_EXE goto :have_exe
set "OC2_INFO_EXE=%~dp0..\..\.tmp\oc2-info-target\release\oc2-info.exe"

:have_exe
if exist "%OC2_INFO_EXE%" goto :run
set "OC2_INFO_EXE=%~dp0oc2-info.exe"
if exist "%OC2_INFO_EXE%" goto :run

echo Cannot find oc2-info.exe:
echo   %~dp0..\..\.tmp\oc2-info-target\release\oc2-info.exe
echo Set OC2_INFO_EXE to override the path.
echo Build it with: cd tools\oc2-info ^&^& cargo build --release
set "OC2_INFO_CODE=2"
goto :finish

:run
rem No arguments: print the full help instead of "missing --info".
if not "%~1"=="" goto :forward
"%OC2_INFO_EXE%" --help
set "OC2_INFO_CODE=%ERRORLEVEL%"
goto :finish

:forward
rem %* forwards the arguments verbatim: quoting, line continuations and
rem redirections stay the caller's decision; the script never re-assembles them.
"%OC2_INFO_EXE%" %*
set "OC2_INFO_CODE=%ERRORLEVEL%"

:finish
if defined OC2_INFO_OLD_CP chcp %OC2_INFO_OLD_CP% >nul
pause
exit /b %OC2_INFO_CODE%
