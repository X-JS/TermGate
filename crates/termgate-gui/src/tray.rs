use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Ensures only one TermGate process runs per user session.
///
/// Returns `true` for the primary instance. If another instance already owns
/// the single-instance lock, its main window is brought back to the foreground
/// and `false` is returned so this process can exit.
pub fn acquire_single_instance() -> bool {
    #[cfg(windows)]
    {
        windows_impl::acquire_single_instance()
    }
    #[cfg(not(windows))]
    {
        true
    }
}

/// Native system-tray icon used to keep TermGate alive while its window is hidden.
///
/// On Windows this owns a small hidden window on a dedicated thread that receives
/// `Shell_NotifyIconW` callbacks and shows the right-click menu ("显示主窗口" / "退出").
pub struct TrayIcon {
    shared: Arc<TrayShared>,
    #[cfg(windows)]
    hwnd: isize,
    #[cfg(windows)]
    thread: Option<std::thread::JoinHandle<()>>,
}

struct TrayShared {
    show_requested: AtomicBool,
    exit_requested: AtomicBool,
    zh: AtomicBool,
    ctx: egui::Context,
    #[cfg(windows)]
    taskbar_created_msg: std::sync::atomic::AtomicU32,
    #[cfg(windows)]
    show_request_msg: std::sync::atomic::AtomicU32,
}

impl TrayIcon {
    pub fn new(ctx: &egui::Context, zh: bool) -> Self {
        let shared = Arc::new(TrayShared {
            show_requested: AtomicBool::new(false),
            exit_requested: AtomicBool::new(false),
            zh: AtomicBool::new(zh),
            ctx: ctx.clone(),
            #[cfg(windows)]
            taskbar_created_msg: std::sync::atomic::AtomicU32::new(0),
            #[cfg(windows)]
            show_request_msg: std::sync::atomic::AtomicU32::new(0),
        });
        #[cfg(windows)]
        {
            windows_impl::start(shared)
        }
        #[cfg(not(windows))]
        {
            Self { shared }
        }
    }

    /// Whether the tray icon is actually present. When it is not, closing the
    /// window must exit normally instead of hiding it with no way back.
    pub fn supported(&self) -> bool {
        #[cfg(windows)]
        {
            self.hwnd != 0
        }
        #[cfg(not(windows))]
        {
            false
        }
    }

    pub fn set_zh(&self, zh: bool) {
        self.shared.zh.store(zh, Ordering::Relaxed);
    }

    pub fn take_show_request(&self) -> bool {
        self.shared.show_requested.swap(false, Ordering::AcqRel)
    }

    pub fn take_exit_request(&self) -> bool {
        self.shared.exit_requested.swap(false, Ordering::AcqRel)
    }

    /// Remove the tray icon and stop the tray thread. Idempotent.
    pub fn remove(&mut self) {
        #[cfg(windows)]
        windows_impl::stop(self);
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(windows)]
mod windows_impl {
    use std::mem::size_of;
    use std::ptr;
    use std::sync::Arc;
    use std::sync::OnceLock;
    use std::sync::atomic::Ordering;
    use std::time::Duration;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM,
    };
    use windows_sys::Win32::System::LibraryLoader::GetModuleHandleW;
    use windows_sys::Win32::System::Threading::CreateMutexW;
    use windows_sys::Win32::UI::Shell::{
        NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NOTIFYICONDATAW, Shell_NotifyIconW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow,
        DispatchMessageW, FindWindowW, GWLP_USERDATA, GetCursorPos, GetMessageW,
        GetWindowLongPtrW, IDI_APPLICATION, LoadIconW, MF_STRING, MSG, PostMessageW,
        PostQuitMessage, RegisterClassExW, RegisterWindowMessageW, SetForegroundWindow,
        SetWindowLongPtrW, TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
        TrackPopupMenu, TranslateMessage, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_DESTROY,
        WM_LBUTTONDBLCLK, WM_LBUTTONUP, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW, WS_OVERLAPPED,
    };

    use super::{TrayIcon, TrayShared};

    const TRAY_ICON_ID: u32 = 1;
    const TRAY_CALLBACK_MESSAGE: u32 = WM_APP + 1;
    const MENU_SHOW: usize = 1;
    const MENU_EXIT: usize = 2;
    const APP_ICON_ID: usize = 1;
    const TRAY_WINDOW_CLASS: &str = "TermGateTrayWindow";
    const SINGLE_INSTANCE_MUTEX_NAME: &str = "Local\\TermGateSingleInstance";
    const SHOW_REQUEST_MESSAGE_NAME: &str = "TermGateShowMainWindow";

    static INSTANCE_MUTEX: OnceLock<isize> = OnceLock::new();

    pub(super) fn acquire_single_instance() -> bool {
        let name = utf16(SINGLE_INSTANCE_MUTEX_NAME);
        let handle = unsafe { CreateMutexW(ptr::null(), 0, name.as_ptr()) };
        if handle.is_null() {
            return true;
        }
        if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
            unsafe {
                CloseHandle(handle);
            }
            notify_existing_instance();
            return false;
        }
        let _ = INSTANCE_MUTEX.set(handle as isize);
        true
    }

    fn notify_existing_instance() {
        let class_name = utf16(TRAY_WINDOW_CLASS);
        let message_name = utf16(SHOW_REQUEST_MESSAGE_NAME);
        let show_message = unsafe { RegisterWindowMessageW(message_name.as_ptr()) };
        for _ in 0..60 {
            let hwnd = unsafe { FindWindowW(class_name.as_ptr(), ptr::null()) };
            if !hwnd.is_null() {
                if show_message != 0 {
                    unsafe {
                        PostMessageW(hwnd, show_message, 0, 0);
                    }
                }
                return;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    pub(super) fn start(shared: Arc<TrayShared>) -> TrayIcon {
        let (ready_tx, ready_rx) = std::sync::mpsc::channel::<isize>();
        let thread_shared = shared.clone();
        let thread = std::thread::Builder::new()
            .name("termgate-tray".to_owned())
            .spawn(move || run(thread_shared, ready_tx))
            .ok();
        let hwnd = if thread.is_some() {
            ready_rx.recv().unwrap_or(0)
        } else {
            0
        };
        TrayIcon {
            shared,
            hwnd,
            thread,
        }
    }

    pub(super) fn stop(tray: &mut TrayIcon) {
        if let Some(thread) = tray.thread.take() {
            if tray.hwnd != 0 {
                unsafe {
                    PostMessageW(tray.hwnd as HWND, WM_CLOSE, 0, 0);
                }
                tray.hwnd = 0;
            }
            let _ = thread.join();
        }
    }

    fn run(shared: Arc<TrayShared>, ready: std::sync::mpsc::Sender<isize>) {
        let hwnd = unsafe { create_window(&shared) };
        if hwnd.is_null() {
            let _ = ready.send(0);
            return;
        }
        unsafe {
            add_icon(hwnd);
        }
        let _ = ready.send(hwnd as isize);
        unsafe {
            message_loop();
            remove_icon(hwnd);
        }
    }

    unsafe fn create_window(shared: &Arc<TrayShared>) -> HWND {
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let class_name = utf16(TRAY_WINDOW_CLASS);
        let window_name = utf16("TermGate");
        let wc = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: 0,
            lpfnWndProc: Some(window_proc),
            cbClsExtra: 0,
            cbWndExtra: 0,
            hInstance: hinstance,
            hIcon: ptr::null_mut(),
            hCursor: ptr::null_mut(),
            hbrBackground: ptr::null_mut(),
            lpszMenuName: ptr::null(),
            lpszClassName: class_name.as_ptr(),
            hIconSm: ptr::null_mut(),
        };
        unsafe {
            RegisterClassExW(&wc);
        }
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                class_name.as_ptr(),
                window_name.as_ptr(),
                WS_OVERLAPPED,
                0,
                0,
                0,
                0,
                ptr::null_mut(),
                ptr::null_mut(),
                hinstance,
                ptr::null(),
            )
        };
        if hwnd.is_null() {
            return hwnd;
        }
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Arc::as_ptr(shared) as isize);
        }
        let taskbar_created = utf16("TaskbarCreated");
        let taskbar_msg = unsafe { RegisterWindowMessageW(taskbar_created.as_ptr()) };
        shared
            .taskbar_created_msg
            .store(taskbar_msg, Ordering::Relaxed);
        let show_request = utf16(SHOW_REQUEST_MESSAGE_NAME);
        let show_msg = unsafe { RegisterWindowMessageW(show_request.as_ptr()) };
        shared
            .show_request_msg
            .store(show_msg, Ordering::Relaxed);
        hwnd
    }

    unsafe fn message_loop() {
        let mut msg = MSG::default();
        while unsafe { GetMessageW(&mut msg, ptr::null_mut(), 0, 0) } > 0 {
            unsafe {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
    }

    unsafe fn add_icon(hwnd: HWND) {
        let hinstance = unsafe { GetModuleHandleW(ptr::null()) };
        let mut hicon = unsafe { LoadIconW(hinstance, APP_ICON_ID as *const u16) };
        if hicon.is_null() {
            hicon = unsafe { LoadIconW(ptr::null_mut(), IDI_APPLICATION) };
        }
        let mut data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            uFlags: NIF_MESSAGE | NIF_ICON | NIF_TIP,
            uCallbackMessage: TRAY_CALLBACK_MESSAGE,
            hIcon: hicon,
            ..NOTIFYICONDATAW::default()
        };
        for (slot, unit) in data.szTip.iter_mut().zip("TermGate".encode_utf16()) {
            *slot = unit;
        }
        unsafe {
            Shell_NotifyIconW(NIM_ADD, &data);
        }
    }

    unsafe fn remove_icon(hwnd: HWND) {
        let data = NOTIFYICONDATAW {
            cbSize: size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: hwnd,
            uID: TRAY_ICON_ID,
            ..NOTIFYICONDATAW::default()
        };
        unsafe {
            Shell_NotifyIconW(NIM_DELETE, &data);
        }
    }

    unsafe fn show_menu(hwnd: HWND, shared: &TrayShared) {
        let menu = unsafe { CreatePopupMenu() };
        if menu.is_null() {
            return;
        }
        let zh = shared.zh.load(Ordering::Relaxed);
        let show_label = utf16(if zh {
            "显示主窗口"
        } else {
            "Show Main Window"
        });
        let exit_label = utf16(if zh { "退出" } else { "Exit" });
        unsafe {
            AppendMenuW(menu, MF_STRING, MENU_SHOW, show_label.as_ptr());
            AppendMenuW(menu, MF_STRING, MENU_EXIT, exit_label.as_ptr());
        }
        let mut cursor = POINT::default();
        unsafe {
            GetCursorPos(&mut cursor);
            SetForegroundWindow(hwnd);
        }
        let command = unsafe {
            TrackPopupMenu(
                menu,
                TPM_RIGHTBUTTON | TPM_RETURNCMD | TPM_BOTTOMALIGN | TPM_LEFTALIGN,
                cursor.x,
                cursor.y,
                0,
                hwnd,
                ptr::null(),
            )
        };
        unsafe {
            PostMessageW(hwnd, WM_NULL, 0, 0);
            DestroyMenu(menu);
        }
        match command as usize {
            MENU_SHOW => request_show(shared),
            MENU_EXIT => request_exit(shared),
            _ => {}
        }
    }

    fn request_show(shared: &TrayShared) {
        shared.show_requested.store(true, Ordering::Release);
        shared.ctx.request_repaint();
    }

    fn request_exit(shared: &TrayShared) {
        shared.exit_requested.store(true, Ordering::Release);
        shared.ctx.request_repaint();
    }

    fn utf16(text: &str) -> Vec<u16> {
        text.encode_utf16().chain(std::iter::once(0)).collect()
    }

    unsafe extern "system" fn window_proc(
        hwnd: HWND,
        msg: u32,
        wparam: WPARAM,
        lparam: LPARAM,
    ) -> LRESULT {
        if msg == TRAY_CALLBACK_MESSAGE {
            let event = (lparam as u32) & 0xFFFF;
            let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayShared;
            if !raw.is_null() {
                let shared = unsafe { &*raw };
                match event {
                    WM_LBUTTONUP | WM_LBUTTONDBLCLK => request_show(shared),
                    WM_RBUTTONUP | WM_CONTEXTMENU => unsafe { show_menu(hwnd, shared) },
                    _ => {}
                }
            }
            return 0;
        }
        if msg == WM_CLOSE {
            unsafe {
                remove_icon(hwnd);
                DestroyWindow(hwnd);
            }
            return 0;
        }
        if msg == WM_DESTROY {
            unsafe {
                PostQuitMessage(0);
            }
            return 0;
        }
        let raw = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) } as *const TrayShared;
        if !raw.is_null() {
            let shared = unsafe { &*raw };
            let show_msg = shared.show_request_msg.load(Ordering::Relaxed);
            if show_msg != 0 && msg == show_msg {
                request_show(shared);
                return 0;
            }
            let taskbar_msg = shared.taskbar_created_msg.load(Ordering::Relaxed);
            if taskbar_msg != 0 && msg == taskbar_msg {
                unsafe {
                    add_icon(hwnd);
                }
                return 0;
            }
        }
        unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
    }
}
