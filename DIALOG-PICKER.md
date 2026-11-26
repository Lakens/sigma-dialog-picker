# Sigma Dialog Picker

A personal copy of [Sigma File Manager](https://github.com/aleksey-hoffman/sigma-file-manager)
that replaces the standard Windows **Save**, **Open** and **Select Folder** windows of other
programs with Sigma.

When a program opens one of those windows, Sigma Dialog Picker makes it invisible, opens Sigma
at the same folder, and shows a bar along the bottom of Sigma's window:

- **Save**: type or keep the file name and press Save (or Enter). Selecting a file copies its
  name; double-clicking a file saves over it (Windows still asks whether to replace it).
- **Open**: select one or more files and press Open, or double-click a file.
- **Select folder**: open the folder (or select it) and press Select folder.
- **Cancel** (or Escape in the file name box, or closing Sigma's window) cancels the program's window.
- **Use Windows window** shows the program's own Windows window instead.

Hold **Shift** while a program opens its file window to keep the normal Windows window.

Programs running as administrator are left alone (Windows does not let a normal program change
their windows). Programs that draw their own file windows instead of using the Windows ones are
not affected.

## It is a separate program

- Name: *Sigma Dialog Picker*, program file `sigma-dialog-picker.exe`.
- Settings folder: `%APPDATA%\com.sigma-file-manager.dialog-picker` (the regular Sigma uses
  `com.sigma-file-manager.app`). The two never share settings.
- It cannot be made the default file manager, and it does not update itself; it is updated by
  rebuilding it from this folder.

## Where the changes are

Git branch `dialog-picker`; the original project is the git remote `upstream`.

New files:

- `src-tauri/src/dialog_picker.rs`: watches for the Windows file windows, hides them, reads
  their folder and file name, fills in the chosen path and presses the window's button.
- `src/modules/dialog-picker/`: the bar (`components/dialog-picker-bar.vue`) and its data
  (`stores/dialog-picker.ts`).
- `.cargo/config.toml`: puts Rust's build output in `C:\Users\dlakens\.cargo-targets\sigma-dialog-picker`,
  outside OneDrive.

Small changes to Sigma's own files (these are where a later Sigma release can conflict):

| File | Change |
| --- | --- |
| `README.md` | replaced with this fork's description (on a merge conflict, keep this version) |
| `src-tauri/tauri.conf.json` | program name, program file name, identifier, window title |
| `src-tauri/src/app_dirs.rs` | the same identifier, used before the program has fully started |
| `src-tauri/src/default_file_manager.rs` | "set as default file manager" always unavailable |
| `src-tauri/src/app_updater.rs` | self-updating always off |
| `src-tauri/src/lib.rs` | registers the new module, starts it, cancels when Sigma's window is closed |
| `src-tauri/build.rs` | the launcher can be built outside OneDrive (`SFM_LAUNCHER_TARGET_DIR`) |
| `src-tauri/Cargo.toml` | adds the `Win32_UI_Accessibility` Windows feature (window event hook) |
| `src/layouts/window/app.vue` | places the bar at the bottom of the window |
| `src/stores/runtime/navigator-selection.ts` | keeps the active pane's folder |
| `src/modules/navigator/pages/navigator.vue` | reports the active pane's folder |
| `src/modules/navigator/components/file-browser/composables/use-file-browser-navigation.ts` | a double-clicked file is chosen instead of opened while picking |

## Rebuilding

```
npm ci
npx tauri build --bundles nsis
```

The installer is written to
`C:\Users\dlakens\.cargo-targets\sigma-dialog-picker\release\bundle\nsis\`.
Close Sigma Dialog Picker (tray icon, Quit) before running a new installer.

## Bringing in a new Sigma release

```
git fetch upstream --tags
git merge v2.4.0        # the new release tag
```

Resolve any conflicts in the files listed above, then rebuild.
