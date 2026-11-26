# Sigma Dialog Picker

A personal fork of [Sigma File Manager](https://github.com/aleksey-hoffman/sigma-file-manager)
by Aleksey Hoffman that replaces the standard Windows **Save**, **Open** and **Select Folder**
windows of other programs with Sigma.

When any program opens one of those windows (Save As in Notepad, a browser download, Export in
an office program), Sigma Dialog Picker makes the Windows window invisible, opens Sigma at the
same folder, and shows a bar along the bottom of Sigma's window. You choose the location in
Sigma; the path is filled into the program's own window, which then closes as if you had used
it directly.

Windows only. Built from Sigma File Manager 2.3.0.

## Using it

| Window | What to do in Sigma |
| --- | --- |
| Save | Keep or type the file name and press **Save** (or Enter). Selecting a file copies its name; double-clicking a file saves over it, and Windows still asks whether to replace it. |
| Open | Select one or more files and press **Open**, or double-click a file. |
| Select folder | Go to the folder (or select it) and press **Select folder**. |

- **Cancel**, Escape in the file name box, or closing Sigma's window cancels the program's window.
- **Use Windows window** brings back the program's own Windows window.
- Holding **Shift** while a program opens its file window keeps the normal Windows window.
- To switch it off, right-click the tray icon and choose **Quit**.

## Limits

- Programs running as administrator are left alone: Windows does not let a normal program change
  their windows.
- Programs that draw their own file windows instead of using the standard Windows ones are not
  affected.
- The program's extra options in its Save window (such as "Save as type" or "Encoding") are not
  available; the program uses its default.

## How it works

A window event hook notices every window that becomes visible. Standard Windows file windows
(class `#32770` with a `DUIViewWndClassName` child) are made fully transparent at once. Their kind,
folder and suggested name are read from their controls (file name box 1001 = Save, 1148 = Open,
1152 = Select Folder). After you choose, the path is written into that file name box and the
window is sent the same command its OK button sends. If the window is still open afterwards (for
example after answering "No" to "replace this file?"), Sigma asks again.

It is a separate program from Sigma File Manager (`sigma-dialog-picker.exe`, settings in
`%APPDATA%\com.sigma-file-manager.dialog-picker`), so both can be installed side by side. It
cannot be set as the default file manager and does not update itself.

A log of detected windows and choices is written to
`%APPDATA%\com.sigma-file-manager.dialog-picker\dialog-picker.log`.

## Building

Requires Node.js 24.16 or newer, Rust, and the Visual Studio C++ build tools.

```
npm ci
npx tauri build --bundles nsis
```

The list of changed files, build settings and how to merge new Sigma releases are in
[DIALOG-PICKER.md](DIALOG-PICKER.md).

## License

GPL-3.0-or-later, like Sigma File Manager. All credit for the file manager itself goes to
[Aleksey Hoffman](https://github.com/aleksey-hoffman); see the
[original README](https://github.com/aleksey-hoffman/sigma-file-manager#readme).
