// SPDX-License-Identifier: GPL-3.0-or-later
// License: GNU GPLv3 or later. See the license file in the project root for more information.

//! Sigma Dialog Picker: replaces the standard Windows Save, Open and Select
//! Folder windows of other programs with Sigma.
//!
//! How it works:
//! 1. A system-wide window event hook reports every window that becomes
//!    visible. Windows of class `#32770` that contain a `DUIViewWndClassName`
//!    child are the standard Windows file windows ("common item dialogs").
//! 2. Such a window is made fully transparent at once, so the user never sees
//!    it, and its kind, current folder and suggested file name are read from
//!    its controls (file name box 1001 = Save, 1148 = Open, 1152 = Folder).
//! 3. Sigma's main window is shown with a picker bar (see the frontend module
//!    `src/modules/dialog-picker`). The user chooses a path there.
//! 4. The chosen path is written into the hidden window's file name box and
//!    the hidden window is sent the same command its OK button sends. Cancel
//!    sends the Cancel command. "Use Windows window" makes it visible again.
//! 5. If the hidden window is still open after a confirm (for example the
//!    user answered "No" to Windows' own "replace this file?" question), the
//!    picker is shown again.
//!
//! Windows of programs running as administrator cannot be changed by a normal
//! program, so they are left alone and appear normally. Holding Shift while a
//! file window opens also leaves it alone.

pub const IS_DIALOG_PICKER_BUILD: bool = true;

#[cfg(windows)]
pub use imp::*;

#[cfg(not(windows))]
pub fn init(_app: &tauri::AppHandle) {}

#[cfg(not(windows))]
pub fn handle_main_window_close(_app: &tauri::AppHandle) {}

#[cfg(not(windows))]
#[tauri::command]
pub fn dialog_picker_get_active() -> Option<()> {
    None
}

#[cfg(not(windows))]
#[tauri::command]
pub fn dialog_picker_respond(
    _id: u64,
    _action: String,
    _paths: Vec<String>,
) -> Result<(), String> {
    Err("The dialog picker only works on Windows".to_string())
}

#[cfg(windows)]
mod imp {
    use serde::Serialize;
    use std::collections::VecDeque;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::mpsc::{channel, Receiver, Sender};
    use std::sync::{Mutex, OnceLock};
    use std::thread;
    use std::time::{Duration, Instant};
    use tauri::{AppHandle, Emitter, Manager};
    use windows::core::{w, PWSTR};
    use windows::Win32::Foundation::{CloseHandle, BOOL, COLORREF, HWND, LPARAM, WPARAM};
    use windows::Win32::System::Threading::{
        OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32,
        PROCESS_QUERY_LIMITED_INFORMATION,
    };
    use windows::Win32::UI::Accessibility::{SetWinEventHook, HWINEVENTHOOK};
    use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetAsyncKeyState, IsWindowEnabled, VK_SHIFT};
    use windows::Win32::UI::WindowsAndMessaging::{
        BringWindowToTop, DispatchMessageW, EnumChildWindows, FindWindowExW, GetAncestor,
        GetClassNameW, GetDlgCtrlID, GetForegroundWindow, GetMessageW, GetWindow,
        GetWindowLongPtrW, GetWindowThreadProcessId, IsIconic, IsWindow, IsWindowVisible,
        PostMessageW, SendMessageTimeoutW, SetForegroundWindow, SetLayeredWindowAttributes,
        SetWindowLongPtrW, ShowWindow, TranslateMessage, SW_RESTORE,
        CHILDID_SELF, EVENT_OBJECT_SHOW, GA_ROOT, GWL_EXSTYLE, GW_OWNER, LWA_ALPHA, MSG,
        OBJID_WINDOW, SMTO_ABORTIFHUNG, WINEVENT_OUTOFCONTEXT, WINEVENT_SKIPOWNPROCESS,
        WM_COMMAND, WM_GETTEXT, WM_GETTEXTLENGTH, WM_SETTEXT, WS_EX_LAYERED,
    };

    const REQUEST_EVENT: &str = "dialog-picker:request";
    const CLOSED_EVENT: &str = "dialog-picker:closed";

    const FILE_NAME_BOX_SAVE: i32 = 1001;
    const FILE_NAME_BOX_OPEN: i32 = 1148;
    const FILE_NAME_BOX_FOLDER: i32 = 1152;
    const COMMAND_OK: usize = 1;
    const COMMAND_CANCEL: usize = 2;

    /// How long to wait for a new `#32770` window to show its file view.
    const FILE_VIEW_WAIT: Duration = Duration::from_millis(500);
    /// How long to wait for a new file window to fill in its folder and file name.
    const CONTENT_WAIT: Duration = Duration::from_millis(2500);
    /// After a confirm: how long the hidden window must stay open and usable
    /// before the picker is shown again.
    const STILL_OPEN_AFTER_CONFIRM: Duration = Duration::from_millis(900);
    const WATCH_INTERVAL: Duration = Duration::from_millis(150);

    #[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub enum DialogKind {
        Save,
        Open,
        Folder,
    }

    /// What the frontend receives for one file window.
    #[derive(Clone, Debug, Serialize)]
    #[serde(rename_all = "camelCase")]
    pub struct PickerRequest {
        pub id: u64,
        pub kind: DialogKind,
        /// The file window's own title, such as "Save As" or "Export PDF".
        pub dialog_title: String,
        /// The requesting program's file name without ".exe", such as "notepad".
        pub app_name: String,
        /// The title of the program window that opened the file window.
        pub owner_title: String,
        /// The folder the file window started in, if it is a real folder.
        pub folder: Option<String>,
        /// The file name the program suggested (Save windows only).
        pub file_name: String,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    enum Phase {
        /// Waiting for the user to choose in Sigma.
        Choosing,
        /// A path was filled in and OK was sent; waiting for the window to close.
        Submitted { at: Instant },
    }

    #[derive(Clone, Debug)]
    struct TrackedDialog {
        request: PickerRequest,
        hwnd: isize,
        owner_hwnd: isize,
        file_name_box: isize,
        original_ex_style: isize,
        phase: Phase,
        enabled_since: Option<Instant>,
    }

    #[derive(Default)]
    struct State {
        active: Option<TrackedDialog>,
        queue: VecDeque<TrackedDialog>,
    }

    /// Everything that touches Sigma's own window. These run on one separate
    /// thread, never while the state lock is held: Sigma's window functions
    /// wait for Sigma's main thread, and the main thread can itself be waiting
    /// for the state lock (when the user closes the window).
    enum UiAction {
        /// Show the picker for this request.
        Show(PickerRequest),
        /// Hide Sigma's window again if it was hidden before the picker opened.
        HideIfItWasHidden,
        /// Forget the remembered visibility (the user closed Sigma's window).
        ForgetVisibility,
        /// The program closed its file window before the user chose.
        Closed(u64),
        /// Give the keyboard to this window.
        Foreground(isize),
    }

    static APP: OnceLock<AppHandle> = OnceLock::new();
    static STATE: OnceLock<Mutex<State>> = OnceLock::new();
    static NEW_WINDOWS: OnceLock<Mutex<Sender<isize>>> = OnceLock::new();
    static UI_ACTIONS: OnceLock<Mutex<Sender<UiAction>>> = OnceLock::new();
    static NEXT_ID: AtomicU64 = AtomicU64::new(1);

    fn state() -> &'static Mutex<State> {
        STATE.get_or_init(|| Mutex::new(State::default()))
    }

    fn hwnd(value: isize) -> HWND {
        HWND(value as *mut core::ffi::c_void)
    }

    pub fn init(app: &AppHandle) {
        if APP.set(app.clone()).is_err() {
            return;
        }
        let (sender, receiver) = channel::<isize>();
        let _ = NEW_WINDOWS.set(Mutex::new(sender));
        let (ui_sender, ui_receiver) = channel::<UiAction>();
        let _ = UI_ACTIONS.set(Mutex::new(ui_sender));

        thread::Builder::new()
            .name("dialog-picker-hook".into())
            .spawn(run_hook_thread)
            .expect("failed to start dialog picker hook thread");
        thread::Builder::new()
            .name("dialog-picker-inspector".into())
            .spawn(move || run_inspector(receiver))
            .expect("failed to start dialog picker inspector thread");
        thread::Builder::new()
            .name("dialog-picker-ui".into())
            .spawn(move || run_ui_thread(ui_receiver))
            .expect("failed to start dialog picker window thread");
        thread::Builder::new()
            .name("dialog-picker-watch".into())
            .spawn(run_watch_loop)
            .expect("failed to start dialog picker watch thread");
    }

    // ----- Step 1: notice new windows -------------------------------------

    fn run_hook_thread() {
        unsafe {
            let hook = SetWinEventHook(
                EVENT_OBJECT_SHOW,
                EVENT_OBJECT_SHOW,
                None,
                Some(on_window_event),
                0,
                0,
                WINEVENT_OUTOFCONTEXT | WINEVENT_SKIPOWNPROCESS,
            );
            if hook.is_invalid() {
                log("could not start watching for file windows (window event hook refused)");
                return;
            }
            log("started; watching for file windows");
            // Out-of-context hooks are delivered through this thread's message queue.
            let mut message = MSG::default();
            while GetMessageW(&mut message, HWND::default(), 0, 0).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }

    unsafe extern "system" fn on_window_event(
        _hook: HWINEVENTHOOK,
        _event: u32,
        window: HWND,
        object_id: i32,
        child_id: i32,
        _thread: u32,
        _time: u32,
    ) {
        if object_id != OBJID_WINDOW.0 || child_id != CHILDID_SELF as i32 || window.is_invalid() {
            return;
        }
        if GetAncestor(window, GA_ROOT) != window || class_name(window) != "#32770" {
            return;
        }
        // Hide at once when this is already recognisable as a file window, so
        // it does not flash on screen. The inspector thread does the rest.
        if is_file_window(window) && !shift_is_held() {
            let _ = make_transparent(window);
        }
        if let Some(sender) = NEW_WINDOWS.get() {
            if let Ok(sender) = sender.lock() {
                let _ = sender.send(window.0 as isize);
            }
        }
    }

    // ----- Step 2: recognise and read the file window ---------------------

    fn run_inspector(receiver: Receiver<isize>) {
        while let Ok(raw) = receiver.recv() {
            if is_already_tracked(raw) {
                continue;
            }
            // One short-lived thread per window, so waiting on one window (or
            // on a message box that turns out not to be a file window) never
            // delays another.
            let _ = thread::Builder::new()
                .name("dialog-picker-inspect".into())
                .spawn(move || {
                    if let Some(dialog) = inspect_new_window(hwnd(raw)) {
                        enqueue(dialog);
                    }
                });
        }
    }

    fn is_already_tracked(raw: isize) -> bool {
        let state = state().lock().unwrap();
        state.active.as_ref().is_some_and(|d| d.hwnd == raw)
            || state.queue.iter().any(|d| d.hwnd == raw)
    }

    fn inspect_new_window(window: HWND) -> Option<TrackedDialog> {
        // The file view inside the window may appear a moment after the window.
        let file_view_deadline = Instant::now() + FILE_VIEW_WAIT;
        while !is_file_window(window) {
            if Instant::now() > file_view_deadline || !unsafe { IsWindow(window) }.as_bool() {
                return None;
            }
            thread::sleep(Duration::from_millis(40));
        }
        let deadline = Instant::now() + CONTENT_WAIT;

        if shift_is_held() {
            restore_visibility(window, None);
            log(&format!("file window of '{}' left alone: Shift held", process_name(window)));
            return None;
        }

        let original_ex_style = match make_transparent(window) {
            Some(style) => style,
            None => {
                // Most likely the program runs as administrator. Leave it alone.
                restore_visibility(window, None);
                log(&format!(
                    "file window of '{}' left alone: Windows refused to hide it (administrator program?)",
                    process_name(window)
                ));
                return None;
            }
        };

        // Wait until the file name box exists and the address bar shows a folder.
        let mut controls = read_controls(window);
        while controls.file_name_box.is_none() || controls.address.is_none() {
            if Instant::now() > deadline || !unsafe { IsWindow(window) }.as_bool() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
            controls = read_controls(window);
        }

        let (kind, file_name_box) = match controls.file_name_box {
            Some(found) => found,
            None => {
                restore_visibility(window, Some(original_ex_style));
                log(&format!(
                    "file window of '{}' left alone: no known file name box found",
                    process_name(window)
                ));
                return None;
            }
        };

        // A suggested file name can arrive a moment after the box is created.
        thread::sleep(Duration::from_millis(60));
        let file_name = if kind == DialogKind::Save {
            window_text(file_name_box)
        } else {
            String::new()
        };

        let owner = unsafe { GetWindow(window, GW_OWNER) }.unwrap_or_default();
        let folder = controls
            .address
            .as_deref()
            .and_then(folder_from_address_text);

        log(&format!(
            "file window detected: {:?} '{}' of '{}', folder {:?}, suggested name '{}'",
            kind,
            window_text(window),
            process_name(window),
            folder,
            file_name
        ));
        Some(TrackedDialog {
            request: PickerRequest {
                id: NEXT_ID.fetch_add(1, Ordering::SeqCst),
                kind,
                dialog_title: window_text(window),
                app_name: process_name(window),
                owner_title: if owner.is_invalid() { String::new() } else { window_text(owner) },
                folder,
                file_name,
            },
            hwnd: window.0 as isize,
            owner_hwnd: owner.0 as isize,
            file_name_box: file_name_box.0 as isize,
            original_ex_style,
            phase: Phase::Choosing,
            enabled_since: None,
        })
    }

    fn is_file_window(window: HWND) -> bool {
        unsafe { FindWindowExW(window, HWND::default(), w!("DUIViewWndClassName"), None) }
            .map(|child| !child.is_invalid())
            .unwrap_or(false)
    }

    struct Controls {
        file_name_box: Option<(DialogKind, HWND)>,
        address: Option<String>,
    }

    fn read_controls(window: HWND) -> Controls {
        let mut children: Vec<isize> = Vec::new();
        unsafe {
            let _ = EnumChildWindows(
                window,
                Some(collect_child),
                LPARAM(&mut children as *mut Vec<isize> as isize),
            );
        }
        let mut controls = Controls { file_name_box: None, address: None };
        for raw in children {
            let child = hwnd(raw);
            let class = class_name(child);
            if class == "Edit" {
                let kind = match unsafe { GetDlgCtrlID(child) } {
                    FILE_NAME_BOX_SAVE => Some(DialogKind::Save),
                    FILE_NAME_BOX_OPEN => Some(DialogKind::Open),
                    FILE_NAME_BOX_FOLDER => Some(DialogKind::Folder),
                    _ => None,
                };
                // The search box is also an Edit; only the file name boxes have these numbers.
                if let (Some(kind), None) = (kind, controls.file_name_box) {
                    controls.file_name_box = Some((kind, child));
                }
            } else if class == "ToolbarWindow32" && controls.address.is_none() {
                // The address bar's text is "Address: C:\folder" (the word
                // "Address" depends on the Windows language).
                let text = window_text(child);
                if text.contains(": ") && is_inside_address_band(child) {
                    controls.address = Some(text);
                }
            }
        }
        controls
    }

    unsafe extern "system" fn collect_child(child: HWND, list: LPARAM) -> BOOL {
        let list = &mut *(list.0 as *mut Vec<isize>);
        list.push(child.0 as isize);
        BOOL(1)
    }

    fn is_inside_address_band(child: HWND) -> bool {
        use windows::Win32::UI::WindowsAndMessaging::GetParent;
        let mut current = child;
        for _ in 0..4 {
            current = match unsafe { GetParent(current) } {
                Ok(parent) if !parent.is_invalid() => parent,
                _ => return false,
            };
            if class_name(current) == "Breadcrumb Parent" {
                return true;
            }
        }
        false
    }

    /// "Address: C:\Users\me" -> "C:\Users\me", only if that folder exists.
    fn folder_from_address_text(text: &str) -> Option<String> {
        let (_, path) = text.split_once(": ")?;
        let path = path.trim();
        if std::path::Path::new(path).is_dir() {
            Some(path.to_string())
        } else {
            None
        }
    }

    // ----- Step 3: hand the request to Sigma ------------------------------

    fn enqueue(dialog: TrackedDialog) {
        let mut state = state().lock().unwrap();
        let duplicate = state.active.as_ref().is_some_and(|d| d.hwnd == dialog.hwnd)
            || state.queue.iter().any(|d| d.hwnd == dialog.hwnd);
        if duplicate {
            return;
        }
        if state.active.is_none() {
            activate(&mut state, dialog);
        } else {
            state.queue.push_back(dialog);
        }
    }

    fn activate(state: &mut State, dialog: TrackedDialog) {
        ui(UiAction::Show(dialog.request.clone()));
        state.active = Some(dialog);
    }

    fn ui(action: UiAction) {
        if let Some(sender) = UI_ACTIONS.get() {
            if let Ok(sender) = sender.lock() {
                let _ = sender.send(action);
            }
        }
    }

    fn run_ui_thread(receiver: Receiver<UiAction>) {
        // Whether Sigma's window was visible before the current series of
        // picker requests, so it can be hidden again afterwards.
        let mut was_visible: Option<bool> = None;
        while let Ok(action) = receiver.recv() {
            let Some(app) = APP.get() else { continue };
            let window = app.get_webview_window("main");
            match action {
                UiAction::Show(request) => {
                    let Some(window) = window else { continue };
                    let minimized = window.is_minimized().unwrap_or(false);
                    if was_visible.is_none() {
                        was_visible = Some(window.is_visible().unwrap_or(false) && !minimized);
                    }
                    let _ = window.emit(REQUEST_EVENT, &request);
                    if minimized {
                        let _ = window.unminimize();
                    }
                    let _ = window.show();
                    let _ = window.set_focus();
                    let in_front = match window.hwnd() {
                        Ok(raw) => bring_to_front(hwnd(raw.0 as isize)),
                        Err(_) => false,
                    };
                    log(&format!(
                        "request {} ({:?}) from '{}' shown; Sigma in front: {in_front}",
                        request.id, request.kind, request.app_name
                    ));
                }
                UiAction::HideIfItWasHidden => {
                    if was_visible == Some(false) {
                        if let Some(window) = window {
                            let _ = window.hide();
                        }
                    }
                    was_visible = None;
                }
                UiAction::ForgetVisibility => was_visible = None,
                UiAction::Closed(id) => {
                    if let Some(window) = window {
                        let _ = window.emit(CLOSED_EVENT, id);
                    }
                }
                UiAction::Foreground(raw) => {
                    bring_to_front(hwnd(raw));
                }
            }
        }
    }

    /// Windows only lets the program you are working in decide which window
    /// comes to the front. Sigma runs in the background, so it briefly joins
    /// its input handling to that of the window in front (the documented
    /// `AttachThreadInput` method), which lets it bring its own window forward.
    /// Returns whether the window ended up in front.
    fn bring_to_front(target: HWND) -> bool {
        unsafe {
            let foreground = GetForegroundWindow();
            if foreground == target {
                return true;
            }
            let foreground_thread = GetWindowThreadProcessId(foreground, None);
            let target_thread = GetWindowThreadProcessId(target, None);
            let own_thread = GetCurrentThreadId();

            let mut attached: Vec<u32> = Vec::new();
            for thread in [own_thread, target_thread] {
                if foreground_thread != 0
                    && thread != foreground_thread
                    && !attached.contains(&thread)
                    && AttachThreadInput(thread, foreground_thread, true).as_bool()
                {
                    attached.push(thread);
                }
            }

            if IsIconic(target).as_bool() {
                let _ = ShowWindow(target, SW_RESTORE);
            }
            let _ = BringWindowToTop(target);
            let _ = SetForegroundWindow(target);

            for thread in attached {
                let _ = AttachThreadInput(thread, foreground_thread, false);
            }
            GetForegroundWindow() == target
        }
    }

    /// Appends one line to `dialog-picker.log` in the settings folder, so a
    /// problem can be traced afterwards. The file is restarted when it passes 1 MB.
    pub(super) fn log(message: &str) {
        use std::io::Write;
        let Some(app) = APP.get() else { return };
        let Ok(directory) = app.path().app_data_dir() else { return };
        let path = directory.join("dialog-picker.log");
        let too_big = std::fs::metadata(&path).map(|m| m.len() > 1_000_000).unwrap_or(false);
        let file = if too_big {
            std::fs::File::create(&path)
        } else {
            std::fs::OpenOptions::new().create(true).append(true).open(&path)
        };
        if let Ok(mut file) = file {
            let seconds = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0);
            let _ = writeln!(file, "{seconds} {message}");
        }
    }

    /// Returns the request Sigma should show now, for a frontend that starts
    /// after the request was sent.
    #[tauri::command]
    pub fn dialog_picker_get_active() -> Option<PickerRequest> {
        let state = state().lock().unwrap();
        match &state.active {
            Some(dialog) if dialog.phase == Phase::Choosing => Some(dialog.request.clone()),
            _ => None,
        }
    }

    // ----- Step 4: carry out the user's choice ----------------------------

    /// `action` is "confirm" (with `paths`), "cancel" or "windows" (show the
    /// original Windows window instead).
    #[tauri::command]
    pub fn dialog_picker_respond(id: u64, action: String, paths: Vec<String>) -> Result<(), String> {
        let mut state = state().lock().unwrap();
        let Some(dialog) = state.active.as_mut() else {
            return Err("There is no file window waiting for a choice".into());
        };
        if dialog.request.id != id {
            return Err("That file window is no longer waiting for a choice".into());
        }
        let window = hwnd(dialog.hwnd);
        log(&format!("request {id}: user chose '{action}' with {paths:?}"));
        if !unsafe { IsWindow(window) }.as_bool() {
            finish_active(&mut state);
            return Err("The program already closed its file window".into());
        }

        match action.as_str() {
            "confirm" => {
                let text = file_name_box_text(dialog.request.kind, &paths)?;
                set_text(hwnd(dialog.file_name_box), &text)?;
                post_command(window, COMMAND_OK)?;
                dialog.phase = Phase::Submitted { at: Instant::now() };
                dialog.enabled_since = None;
                // Hide Sigma now, so a question from Windows ("replace this
                // file?") is visible over the program.
                if state.queue.is_empty() {
                    ui(UiAction::HideIfItWasHidden);
                }
                Ok(())
            }
            "cancel" => {
                post_command(window, COMMAND_CANCEL)?;
                finish_active(&mut state);
                Ok(())
            }
            "windows" => {
                let original = dialog.original_ex_style;
                // The user handles this window themselves now; stop tracking it.
                state.active = None;
                if state.queue.is_empty() {
                    ui(UiAction::HideIfItWasHidden);
                }
                restore_visibility(window, Some(original));
                ui(UiAction::Foreground(window.0 as isize));
                activate_next(&mut state);
                Ok(())
            }
            other => Err(format!("Unknown dialog picker action: {other}")),
        }
    }

    /// The text that goes into the file name box. Open windows take several
    /// files as quoted full paths: "C:\a.txt" "C:\b.txt".
    fn file_name_box_text(kind: DialogKind, paths: &[String]) -> Result<String, String> {
        let paths: Vec<String> = paths
            .iter()
            .map(|path| path.trim().replace('/', "\\"))
            .filter(|path| !path.is_empty())
            .collect();
        match (kind, paths.len()) {
            (_, 0) => Err("No path was chosen".into()),
            (DialogKind::Open, count) if count > 1 => Ok(paths
                .iter()
                .map(|path| format!("\"{path}\""))
                .collect::<Vec<_>>()
                .join(" ")),
            (_, 1) => Ok(paths[0].clone()),
            _ => Err("Only one path can be chosen here".into()),
        }
    }

    /// Called when the user closes Sigma's window: that counts as Cancel.
    pub fn handle_main_window_close(_app: &AppHandle) {
        let mut state = state().lock().unwrap();
        if state.active.is_some() {
            log("Sigma window closed while a file window was waiting: cancelling");
        }
        if let Some(dialog) = &state.active {
            if dialog.phase == Phase::Choosing {
                let _ = post_command(hwnd(dialog.hwnd), COMMAND_CANCEL);
            }
        }
        // Everything still waiting is cancelled too, so no program is left
        // with an invisible window.
        for dialog in state.queue.drain(..) {
            let _ = post_command(hwnd(dialog.hwnd), COMMAND_CANCEL);
        }
        state.active = None;
        ui(UiAction::ForgetVisibility);
    }

    fn finish_active(state: &mut State) {
        let finished = state.active.take();
        if state.queue.is_empty() {
            ui(UiAction::HideIfItWasHidden);
            if let Some(dialog) = finished {
                // Give the keyboard back to the program that asked.
                let target = if dialog.owner_hwnd != 0 { dialog.owner_hwnd } else { dialog.hwnd };
                ui(UiAction::Foreground(target));
            }
        }
        activate_next(state);
    }

    fn activate_next(state: &mut State) {
        while let Some(next) = state.queue.pop_front() {
            if unsafe { IsWindow(hwnd(next.hwnd)) }.as_bool() {
                activate(state, next);
                return;
            }
        }
    }

    // ----- Step 5: watch the hidden windows -------------------------------

    fn run_watch_loop() {
        loop {
            thread::sleep(WATCH_INTERVAL);
            let mut state = state().lock().unwrap();

            state.queue.retain(|d| unsafe { IsWindow(hwnd(d.hwnd)) }.as_bool());

            let Some(dialog) = state.active.as_mut() else { continue };
            let window = hwnd(dialog.hwnd);

            if !unsafe { IsWindow(window) }.as_bool() {
                // Closed: either our confirm worked, or the program closed it.
                log(&format!("request {}: file window closed", dialog.request.id));
                if dialog.phase == Phase::Choosing {
                    ui(UiAction::Closed(dialog.request.id));
                }
                finish_active(&mut state);
                continue;
            }

            if let Phase::Submitted { at } = dialog.phase {
                // While Windows shows its own question or error box, the hidden
                // window is disabled. Once it is usable again for a while and
                // still open, the choice was not accepted: ask again.
                let enabled = unsafe { IsWindowEnabled(window) }.as_bool();
                if !enabled {
                    dialog.enabled_since = None;
                    continue;
                }
                let since = *dialog.enabled_since.get_or_insert_with(Instant::now);
                if at.elapsed() >= STILL_OPEN_AFTER_CONFIRM && since.elapsed() >= STILL_OPEN_AFTER_CONFIRM {
                    log(&format!(
                        "request {}: file window still open after the choice; asking again",
                        dialog.request.id
                    ));
                    dialog.phase = Phase::Choosing;
                    dialog.enabled_since = None;
                    let again = dialog.clone();
                    activate(&mut state, again);
                }
            }
        }
    }

    // ----- Small Windows helpers -------------------------------------------

    fn shift_is_held() -> bool {
        (unsafe { GetAsyncKeyState(VK_SHIFT.0 as i32) } as u16 & 0x8000) != 0
    }

    fn class_name(window: HWND) -> String {
        let mut buffer = [0u16; 256];
        let length = unsafe { GetClassNameW(window, &mut buffer) };
        String::from_utf16_lossy(&buffer[..length.max(0) as usize])
    }

    /// Reads a window's or control's text, also from other programs.
    fn window_text(window: HWND) -> String {
        unsafe {
            let mut length: usize = 0;
            let ok = SendMessageTimeoutW(
                window,
                WM_GETTEXTLENGTH,
                WPARAM(0),
                LPARAM(0),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut length),
            );
            if ok.0 == 0 || length == 0 {
                return String::new();
            }
            let mut buffer = vec![0u16; length + 1];
            let mut copied: usize = 0;
            let ok = SendMessageTimeoutW(
                window,
                WM_GETTEXT,
                WPARAM(buffer.len()),
                LPARAM(buffer.as_mut_ptr() as isize),
                SMTO_ABORTIFHUNG,
                500,
                Some(&mut copied),
            );
            if ok.0 == 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buffer[..copied.min(length)])
        }
    }

    fn set_text(window: HWND, text: &str) -> Result<(), String> {
        let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let ok = unsafe {
            SendMessageTimeoutW(
                window,
                WM_SETTEXT,
                WPARAM(0),
                LPARAM(wide.as_ptr() as isize),
                SMTO_ABORTIFHUNG,
                2000,
                None,
            )
        };
        if ok.0 == 0 {
            return Err("Could not write the path into the file window".into());
        }
        Ok(())
    }

    /// Sends the same command the window's OK or Cancel button sends. It is
    /// posted (not sent) because the window may show a question box, which
    /// would otherwise block this thread until the user answers.
    fn post_command(window: HWND, command: usize) -> Result<(), String> {
        unsafe { PostMessageW(window, WM_COMMAND, WPARAM(command), LPARAM(0)) }
            .map_err(|error| format!("Could not press the file window's button: {error}"))
    }

    /// Makes a window fully transparent. Returns its previous extended style,
    /// or `None` if Windows refused (for example for programs run as administrator).
    fn make_transparent(window: HWND) -> Option<isize> {
        unsafe {
            let style = GetWindowLongPtrW(window, GWL_EXSTYLE);
            if style & WS_EX_LAYERED.0 as isize == 0 {
                SetWindowLongPtrW(window, GWL_EXSTYLE, style | WS_EX_LAYERED.0 as isize);
            }
            if GetWindowLongPtrW(window, GWL_EXSTYLE) & WS_EX_LAYERED.0 as isize == 0 {
                return None;
            }
            SetLayeredWindowAttributes(window, COLORREF(0), 0, LWA_ALPHA).ok()?;
            Some(style)
        }
    }

    fn restore_visibility(window: HWND, original_ex_style: Option<isize>) {
        unsafe {
            let _ = SetLayeredWindowAttributes(window, COLORREF(0), 255, LWA_ALPHA);
            if let Some(style) = original_ex_style {
                if style & WS_EX_LAYERED.0 as isize == 0 {
                    SetWindowLongPtrW(window, GWL_EXSTYLE, style);
                }
            }
            if IsWindowVisible(window).as_bool() {
                let _ = SetForegroundWindow(window);
            }
        }
    }

    fn process_name(window: HWND) -> String {
        unsafe {
            let mut process_id = 0u32;
            GetWindowThreadProcessId(window, Some(&mut process_id));
            let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process_id) else {
                return String::new();
            };
            let mut buffer = [0u16; 1024];
            let mut length = buffer.len() as u32;
            let result = QueryFullProcessImageNameW(
                process,
                PROCESS_NAME_WIN32,
                PWSTR(buffer.as_mut_ptr()),
                &mut length,
            );
            let _ = CloseHandle(process);
            if result.is_err() {
                return String::new();
            }
            let path = String::from_utf16_lossy(&buffer[..length as usize]);
            std::path::Path::new(&path)
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
                .unwrap_or_default()
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn address_text_gives_existing_folder_only() {
            let windows_dir = std::env::var("WINDIR").unwrap();
            assert_eq!(
                folder_from_address_text(&format!("Address: {windows_dir}")),
                Some(windows_dir.clone())
            );
            assert_eq!(
                folder_from_address_text(&format!("Adres: {windows_dir}")),
                Some(windows_dir)
            );
            assert_eq!(folder_from_address_text("Address: Libraries\\Documents"), None);
            assert_eq!(folder_from_address_text("no colon here"), None);
        }

        #[test]
        fn file_name_box_text_formats_paths() {
            let one = vec!["C:/a/b.txt".to_string()];
            let two = vec!["C:\\a\\b.txt".to_string(), "C:\\a\\c.txt".to_string()];
            assert_eq!(file_name_box_text(DialogKind::Save, &one).unwrap(), "C:\\a\\b.txt");
            assert_eq!(
                file_name_box_text(DialogKind::Open, &two).unwrap(),
                "\"C:\\a\\b.txt\" \"C:\\a\\c.txt\""
            );
            assert!(file_name_box_text(DialogKind::Save, &two).is_err());
            assert!(file_name_box_text(DialogKind::Folder, &[]).is_err());
        }
    }
}
