//! Win32 Native Application Window & Message Pump
//!
//! Provides pure-Rust window creation, message dispatching, and raw hardware
//! input event forwarding for DirectX 12 rendering and X-Ray game loop ticks.

use std::cell::Cell;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use windows::core::{BOOL, PCWSTR, w};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{ClientToScreen, DEVMODEW, ENUM_DISPLAY_SETTINGS_MODE,
    EnumDisplayMonitors, EnumDisplaySettingsW, GetMonitorInfoW, HDC, HMONITOR,
    MonitorFromWindow, ScreenToClient, MONITORINFO, MONITORINFOEXW, MONITOR_DEFAULTTONEAREST};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::{GetRawInputData, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RID_INPUT, RIM_TYPEMOUSE};
use windows::Win32::UI::WindowsAndMessaging::{
    AdjustWindowRectEx, ClipCursor, CreateWindowExW, DefWindowProcW, DestroyWindow, DispatchMessageW,
    GetClientRect, GetCursorPos, GetForegroundWindow, GetWindowLongPtrW, GetWindowPlacement, IsIconic, PeekMessageW, PostQuitMessage,
    LoadCursorW, LoadIconW, RegisterClassExW, SetCursor, SetCursorPos, SetWindowLongPtrW, SetWindowPlacement, SetWindowPos,
    ShowWindow, TranslateMessage, CS_HREDRAW, CS_VREDRAW, CW_USEDEFAULT, GWLP_USERDATA, MSG,
    PM_REMOVE, SW_HIDE, SW_SHOW, WM_CLOSE, WM_DESTROY, WM_KEYDOWN, WM_KEYUP, WM_KILLFOCUS,
    WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MBUTTONDOWN, WM_MBUTTONUP, WM_MOUSEMOVE, WM_MOUSEWHEEL,
    WM_QUIT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_SETFOCUS, WM_SIZE, WM_SYSKEYDOWN, WM_SYSKEYUP,
    HCURSOR, HTCLIENT, IDC_ARROW, WindowFromPoint, WM_INPUT, WM_SETCURSOR, WNDCLASSEXW, WS_EX_APPWINDOW, WS_OVERLAPPEDWINDOW,
    GWL_STYLE, SWP_FRAMECHANGED, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, WINDOWPLACEMENT,
};

use crate::input::{EngineInput, MouseButton};

#[cfg(test)]
#[test]
fn borderless_fullscreen_covers_the_monitor_and_restores_the_client() {
    let mut window = EngineWindow::new(&WindowConfig {
        width: 640,
        height: 480,
        visible: false,
        ..Default::default()
    }).unwrap();
    window.toggle_fullscreen().unwrap();
    let mut monitor = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
    unsafe { GetMonitorInfoW(MonitorFromWindow(window.hwnd(), MONITOR_DEFAULTTONEAREST), &mut monitor).ok().unwrap(); }
    assert_eq!(window.width(), (monitor.rcMonitor.right - monitor.rcMonitor.left) as u32);
    assert_eq!(window.height(), (monitor.rcMonitor.bottom - monitor.rcMonitor.top) as u32);
    window.toggle_fullscreen().unwrap();
    assert_eq!((window.width(), window.height()), (640, 480));
}

#[derive(Debug, Clone)]
pub struct WindowConfig {
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub visible: bool,
}

impl Default for WindowConfig {
    fn default() -> Self {
        Self {
            title: "X-Ray Monolith Pure-Rust Engine".to_string(),
            width: 1280,
            height: 720,
            visible: true,
        }
    }
}

pub(crate) struct Monitor {
    pub id: u32,
    pub primary: bool,
    pub desktop: [u32; 2],
    work: RECT,
    device: [u16; 32],
}

impl Monitor {
    pub fn available() -> Vec<Self> {
        unsafe extern "system" fn collect(handle: HMONITOR, _: HDC, _: *mut RECT, data: LPARAM) -> BOOL {
            let monitors = unsafe { &mut *(data.0 as *mut Vec<Monitor>) };
            let mut info = MONITORINFOEXW::default();
            info.monitorInfo.cbSize = size_of::<MONITORINFOEXW>() as u32;
            if unsafe { GetMonitorInfoW(handle, &mut info.monitorInfo) }.as_bool() {
                let bounds = info.monitorInfo.rcMonitor;
                let name = String::from_utf16_lossy(&info.szDevice);
                let id = name.trim_end_matches('\0').rsplit("DISPLAY").next()
                    .and_then(|number| number.parse::<u32>().ok());
                if let Some(id) = id {
                    monitors.push(Monitor {
                        id, primary: info.monitorInfo.dwFlags & 1 != 0,
                        desktop: [(bounds.right - bounds.left) as u32, (bounds.bottom - bounds.top) as u32],
                        work: info.monitorInfo.rcWork, device: info.szDevice,
                    });
                }
            }
            true.into()
        }
        let mut monitors: Vec<Self> = Vec::new();
        unsafe {
            let _ = EnumDisplayMonitors(None, None, Some(collect), LPARAM((&mut monitors as *mut Vec<Self>) as isize));
        }
        monitors.sort_unstable_by_key(|monitor| monitor.id);
        monitors
    }

    pub fn resolutions(&self) -> Vec<[u32; 2]> {
        let mut sizes = vec![self.desktop];
        for index in 0.. {
            let mut info = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
            if !unsafe { EnumDisplaySettingsW(PCWSTR(self.device.as_ptr()), ENUM_DISPLAY_SETTINGS_MODE(index), &mut info) }.as_bool() {
                break;
            }
            if info.dmPelsWidth >= 640 && info.dmPelsHeight >= 480 {
                sizes.push([info.dmPelsWidth, info.dmPelsHeight]);
            }
        }
        sizes.sort_unstable();
        sizes.dedup();
        sizes
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum WindowEvent {
    Resized { width: u32, height: u32 },
    CloseRequested,
    KeyDown { vk: usize },
    KeyUp { vk: usize },
    MouseMove { x: f32, y: f32 },
    MouseDelta { dx: f32, dy: f32 },
    MouseDown { button: MouseButton },
    MouseUp { button: MouseButton },
    MouseWheel { delta: f32 },
    FocusChanged(bool),
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum CursorMode {
    Captured,
    Hidden,
    System,
    Drawn,
    Menu { drawn: bool, acceleration: bool },
}

impl CursorMode {
    fn has_pointer(self) -> bool {
        matches!(self, Self::System | Self::Drawn | Self::Menu { .. })
    }

    fn raw_menu(self) -> bool {
        matches!(self, Self::Menu { acceleration: false, .. })
    }
}

struct WindowInternalState {
    events: Mutex<Vec<WindowEvent>>,
    is_closed: AtomicBool,
    cursor_mode: Cell<CursorMode>,
    cursor_clip: Cell<Option<RECT>>,
    arrow: HCURSOR,
}

impl WindowInternalState {
    fn release_clip(&self) {
        if self.cursor_clip.take().is_some() {
            unsafe { let _ = ClipCursor(None); }
        }
    }

    fn update_clip(&self, hwnd: HWND) {
        if self.cursor_mode.get() != CursorMode::Captured
            || unsafe { GetForegroundWindow() != hwnd || IsIconic(hwnd).as_bool() }
        {
            self.release_clip();
            return;
        }
        let mut client = RECT::default();
        if unsafe { GetClientRect(hwnd, &mut client) }.is_err() || client.right <= 0 || client.bottom <= 0 {
            self.release_clip();
            return;
        }
        let mut center = POINT { x: client.right / 2, y: client.bottom / 2 };
        if !unsafe { ClientToScreen(hwnd, &mut center) }.as_bool() {
            self.release_clip();
            return;
        }
        let clip = RECT { left: center.x, right: center.x + 1, top: center.y, bottom: center.y + 1 };
        if self.cursor_clip.get() != Some(clip) && unsafe { ClipCursor(Some(&clip)) }.is_ok() {
            self.cursor_clip.set(Some(clip));
        }
    }

    fn set_client_cursor(&self, hwnd: HWND) {
        let arrow = matches!(self.cursor_mode.get(), CursorMode::System | CursorMode::Menu { drawn: false, .. })
            || unsafe { GetForegroundWindow() != hwnd };
        unsafe { SetCursor(arrow.then_some(self.arrow)); }
    }
}

pub struct EngineWindow {
    hwnd: HWND,
    width: u32,
    height: u32,
    windowed: Option<(isize, WINDOWPLACEMENT)>,
    state: Box<WindowInternalState>,
}

impl EngineWindow {
    /// Create and display a native Win32 engine window
    pub fn new(config: &WindowConfig) -> Result<Self, windows::core::Error> {
        Self::new_with_screen_mode(config, false, 0)
    }

    pub(crate) fn new_with_screen_mode(
        config: &WindowConfig,
        borderless: bool,
        monitor: u32,
    ) -> Result<Self, windows::core::Error> {
        let instance = unsafe { GetModuleHandleW(None)? };
        let arrow = unsafe { LoadCursorW(None, IDC_ARROW)? };
        let class_name = w!("XRayMonolithEngineClass");

        // Register window class once
        static CLASS_REGISTERED: AtomicBool = AtomicBool::new(false);
        if !CLASS_REGISTERED.swap(true, Ordering::SeqCst) {
            // winresource's set_icon embeds the executable icon at resource ID 1.
            let icon_resource = windows::core::PCWSTR(1usize as *const u16);
            let icon = unsafe { LoadIconW(Some(instance.into()), icon_resource) }
                .unwrap_or_default();
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                style: CS_HREDRAW | CS_VREDRAW,
                lpfnWndProc: Some(wnd_proc),
                cbClsExtra: 0,
                cbWndExtra: 0,
                hInstance: instance.into(),
                hIcon: icon,
                hCursor: arrow,
                hbrBackground: Default::default(),
                lpszMenuName: windows::core::PCWSTR::null(),
                lpszClassName: class_name,
                hIconSm: Default::default(),
            };
            unsafe {
                let atom = RegisterClassExW(&wc);
                if atom == 0 {
                    // Ignore error if class was already registered by previous instance
                }
            }
        }

        let mut rect = RECT {
            left: 0,
            top: 0,
            right: config.width as i32,
            bottom: config.height as i32,
        };
        unsafe {
            let _ = AdjustWindowRectEx(
                &mut rect,
                WS_OVERLAPPEDWINDOW,
                false,
                WS_EX_APPWINDOW,
            );
        }
        let total_w = rect.right - rect.left;
        let total_h = rect.bottom - rect.top;

        // Encode title into null-terminated UTF-16
        let title_utf16: Vec<u16> = config.title.encode_utf16().chain(std::iter::once(0)).collect();

        let state = Box::new(WindowInternalState {
            events: Mutex::new(Vec::with_capacity(32)),
            is_closed: AtomicBool::new(false),
            cursor_mode: Cell::new(CursorMode::System),
            cursor_clip: Cell::new(None),
            arrow,
        });

        let hwnd = unsafe {
            CreateWindowExW(
                WS_EX_APPWINDOW,
                class_name,
                windows::core::PCWSTR(title_utf16.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                total_w,
                total_h,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };

        // Attach state pointer to window user data
        let state_ptr = &*state as *const WindowInternalState as isize;
        unsafe {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, state_ptr);
        }

        let mut window = Self {
            hwnd,
            width: config.width,
            height: config.height,
            windowed: None,
            state,
        };
        if config.visible {
            // Keep the legacy button and pointer messages for UI while reading raw gameplay motion.
            unsafe { RegisterRawInputDevices(&[RAWINPUTDEVICE {
                usUsagePage: 0x01, usUsage: 0x02, hwndTarget: hwnd, ..Default::default()
            }], size_of::<RAWINPUTDEVICE>() as u32)?; }
            if monitor > 0 {
                window.place_windowed(monitor, [config.width, config.height])?;
            }
            if borderless {
                window.toggle_fullscreen()?;
                if let Some((_, placement)) = &mut window.windowed {
                    placement.showCmd = SW_SHOW.0 as u32;
                }
            }
            unsafe {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
        } else {
            unsafe {
                let _ = ShowWindow(hwnd, SW_HIDE);
            }
        }

        Ok(window)
    }

    #[inline]
    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    #[inline]
    pub fn width(&self) -> u32 {
        self.width
    }

    #[inline]
    pub fn height(&self) -> u32 {
        self.height
    }

    #[inline]
    pub fn is_closed(&self) -> bool {
        self.state.is_closed.load(Ordering::SeqCst)
    }

    pub(crate) fn is_foreground(&self) -> bool {
        unsafe { GetForegroundWindow() == self.hwnd }
    }

    pub(crate) fn is_borderless(&self) -> bool {
        self.windowed.is_some()
    }

    pub(crate) fn apply_display(&mut self, borderless: bool, monitor: u32, size: [u32; 2]) -> windows::core::Result<()> {
        if self.is_borderless() {
            self.toggle_fullscreen()?;
        }
        self.place_windowed(monitor, size)?;
        if borderless {
            self.toggle_fullscreen()?;
        }
        Ok(())
    }

    fn place_windowed(&mut self, monitor: u32, size: [u32; 2]) -> windows::core::Result<()> {
        let mut rect = RECT { right: size[0] as i32, bottom: size[1] as i32, ..Default::default() };
        unsafe { AdjustWindowRectEx(&mut rect, WS_OVERLAPPEDWINDOW, false, WS_EX_APPWINDOW)?; }
        let width = rect.right - rect.left;
        let height = rect.bottom - rect.top;
        let output = (monitor > 0).then(Monitor::available).into_iter().flatten().find(|output| output.id == monitor);
        let (x, y, flags) = if let Some(output) = output {
            let x = output.work.left + ((output.work.right - output.work.left - width) / 2).max(0);
            let y = output.work.top + ((output.work.bottom - output.work.top - height) / 2).max(0);
            (x, y, SWP_NOACTIVATE | SWP_NOZORDER)
        } else {
            (0, 0, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOMOVE)
        };
        unsafe {
            SetWindowPos(self.hwnd, None, x, y, width, height, flags)?;
            GetClientRect(self.hwnd, &mut rect)?;
        }
        self.width = rect.right.max(1) as u32;
        self.height = rect.bottom.max(1) as u32;
        Ok(())
    }

    /// Toggle borderless fullscreen on this window's current monitor.
    pub(crate) fn toggle_fullscreen(&mut self) -> windows::core::Result<()> {
        let hwnd = self.hwnd;
        let flags = SWP_FRAMECHANGED | SWP_NOACTIVATE | SWP_NOZORDER;
        unsafe {
            if let Some((style, placement)) = self.windowed {
                SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                SetWindowPlacement(hwnd, &placement)?;
                SetWindowPos(hwnd, None, 0, 0, 0, 0, flags | SWP_NOMOVE | SWP_NOSIZE)?;
                self.windowed = None;
            } else {
                let style = GetWindowLongPtrW(hwnd, GWL_STYLE);
                let mut placement = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                GetWindowPlacement(hwnd, &mut placement)?;
                let monitor = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
                let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                GetMonitorInfoW(monitor, &mut info).ok()?;
                let bounds = info.rcMonitor;
                SetWindowLongPtrW(hwnd, GWL_STYLE, style & !(WS_OVERLAPPEDWINDOW.0 as isize));
                if let Err(err) = SetWindowPos(
                    hwnd, None, bounds.left, bounds.top, bounds.right - bounds.left, bounds.bottom - bounds.top, flags,
                ) {
                    SetWindowLongPtrW(hwnd, GWL_STYLE, style);
                    let _ = SetWindowPlacement(hwnd, &placement);
                    return Err(err);
                }
                self.windowed = Some((style, placement));
            }
            let mut client = RECT::default();
            GetClientRect(hwnd, &mut client)?;
            self.width = client.right.max(1) as u32;
            self.height = client.bottom.max(1) as u32;
        }
        Ok(())
    }

    /// Enqueue a synthetic window event into the pending queue (useful for automated runtime tests).
    pub fn push_synthetic_event(&self, event: WindowEvent) {
        if let Ok(mut events) = self.state.events.lock() {
            events.push(event);
        }
    }

    pub(crate) fn set_cursor_mode(&self, mode: CursorMode, input: &mut EngineInput) {
        input.set_cursor_locked(mode == CursorMode::Captured);
        let previous = self.state.cursor_mode.replace(mode);
        let was_clipped = self.state.cursor_clip.get().is_some();
        self.state.update_clip(self.hwnd);
        if previous == mode && was_clipped == self.state.cursor_clip.get().is_some() {
            return;
        }
        if !self.is_foreground() {
            return;
        }
        let mut pointer = POINT::default();
        unsafe {
            if GetCursorPos(&mut pointer).is_err() {
                return;
            }
            let over_window = WindowFromPoint(pointer) == self.hwnd;
            if !ScreenToClient(self.hwnd, &mut pointer).as_bool() {
                return;
            }
            if mode.has_pointer() && !previous.has_pointer() {
                input.sync_mouse_position(pointer.x as f32, pointer.y as f32);
            }
            if over_window && (0..self.width as i32).contains(&pointer.x)
                && (0..self.height as i32).contains(&pointer.y) {
                self.state.set_client_cursor(self.hwnd);
            }
        }
    }

    // Correct the native cursor as well so clicks, the system cursor fallback, and
    // the drawn cursor all use the same point. Once outside, let Windows move it.
    fn update_pointer(&self, input: &mut EngineInput, raw_delta: Option<(f32, f32)>) {
        let mut pointer = POINT::default();
        if unsafe { GetCursorPos(&mut pointer) }.is_err()
            || !unsafe { ScreenToClient(self.hwnd, &mut pointer) }.as_bool()
        {
            return;
        }
        if let Some(mut target) = raw_delta.and_then(|delta| {
            raw_menu_target(input.mouse_position(), delta, [self.width, self.height])
        })
            && target != pointer
            && unsafe { ClientToScreen(self.hwnd, &mut target) }.as_bool()
            && self.is_foreground()
            && unsafe { SetCursorPos(target.x, target.y) }.is_ok()
        {
            // Windows can limit the position at a screen edge or an active clip rectangle.
            if unsafe { GetCursorPos(&mut target) }.is_ok()
                && unsafe { ScreenToClient(self.hwnd, &mut target) }.as_bool()
            {
                pointer = target;
            }
        }
        input.on_mouse_move(pointer.x as f32, pointer.y as f32);
    }

    /// Pump Windows event queue and dispatch to `EngineInput`
    pub fn poll_events(&mut self, input: &mut EngineInput) -> bool {
        if self.is_closed() {
            return false;
        }

        input.begin_frame();

        let mut msg = MSG::default();
        unsafe {
            while PeekMessageW(&mut msg, Some(self.hwnd), 0, 0, PM_REMOVE).as_bool() {
                if msg.message == WM_QUIT {
                    self.state.is_closed.store(true, Ordering::SeqCst);
                    return false;
                }
                let _ = TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }

        // Raw input replaces the Windows position only on frames with relative motion.
        let mode = self.state.cursor_mode.get();
        let raw_menu = mode.raw_menu() && self.is_foreground();
        let mut raw_delta = None;
        let mut resync_pointer = false;
        let mut events_guard = self.state.events.lock().unwrap();
        for event in events_guard.drain(..) {
            match event {
                WindowEvent::Resized { width, height } => {
                    if width > 0 && height > 0 {
                        self.width = width;
                        self.height = height;
                        resync_pointer = true;
                    }
                }
                WindowEvent::CloseRequested => {
                    self.state.is_closed.store(true, Ordering::SeqCst);
                }
                WindowEvent::KeyDown { vk } => {
                    input.on_key_down(vk);
                }
                WindowEvent::KeyUp { vk } => {
                    input.on_key_up(vk);
                }
                WindowEvent::MouseMove { x, y } => {
                    if !raw_menu {
                        input.on_mouse_move(x, y);
                    }
                }
                WindowEvent::MouseDelta { dx, dy } => {
                    if input.is_cursor_locked() {
                        input.on_mouse_delta(dx, dy);
                    } else if raw_menu {
                        let (x, y) = raw_delta.get_or_insert((0.0, 0.0));
                        *x += dx;
                        *y += dy;
                    }
                }
                WindowEvent::MouseDown { button } => {
                    input.on_mouse_down(button);
                }
                WindowEvent::MouseUp { button } => {
                    input.on_mouse_up(button);
                }
                WindowEvent::MouseWheel { delta } => {
                    input.on_mouse_wheel(delta);
                }
                WindowEvent::FocusChanged(focused) => {
                    resync_pointer = true;
                    if !focused {
                        input.release_on_focus_loss();
                    }
                }
            }
        }
        drop(events_guard);

        if mode.has_pointer() && self.is_foreground() {
            self.update_pointer(input, if resync_pointer { None } else { raw_delta });
        }

        !self.is_closed()
    }
}

fn raw_menu_target((x, y): (f32, f32), (dx, dy): (f32, f32), [width, height]: [u32; 2]) -> Option<POINT> {
    ((0.0..width as f32).contains(&x) && (0.0..height as f32).contains(&y))
        .then_some(POINT { x: (x + dx).round() as i32, y: (y + dy).round() as i32 })
}

#[cfg(test)]
#[test]
fn raw_menu_moves_one_pixel_per_count_and_can_leave_the_client() {
    let size = [1024, 576];
    let start = (100.0, 150.0);
    let fast = raw_menu_target(start, (100.0, -20.0), size).unwrap();
    let first = raw_menu_target(start, (70.0, -10.0), size).unwrap();
    let second = raw_menu_target((first.x as f32, first.y as f32), (30.0, -10.0), size).unwrap();
    assert_eq!(fast, POINT { x: 200, y: 130 });
    assert_eq!(fast, second);
    assert_eq!(raw_menu_target((1020.0, 30.0), (20.0, 0.0), size), Some(POINT { x: 1040, y: 30 }));
    assert!(raw_menu_target((1040.0, 30.0), (20.0, 0.0), size).is_none());
    assert_eq!(raw_menu_target(start, (0.0, 0.0), size), Some(POINT { x: 100, y: 150 }));
}

impl Drop for EngineWindow {
    fn drop(&mut self) {
        self.state.release_clip();
        if !self.hwnd.0.is_null() {
            unsafe {
                // Clear user data before destroying
                SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

unsafe extern "system" fn wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let user_data = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
    if user_data != 0 {
        let state = unsafe { &*(user_data as *const WindowInternalState) };
        match msg {
            WM_SETCURSOR if (lparam.0 & 0xffff) as u32 == HTCLIENT => {
                state.set_client_cursor(hwnd);
                return LRESULT(1);
            }
            WM_CLOSE => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::CloseRequested);
                return LRESULT(0);
            }
            WM_DESTROY => {
                state.release_clip();
                state.is_closed.store(true, Ordering::SeqCst);
                unsafe { PostQuitMessage(0) };
                return LRESULT(0);
            }
            WM_SIZE => {
                let width = (lparam.0 & 0xFFFF) as u32;
                let height = ((lparam.0 >> 16) & 0xFFFF) as u32;
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::Resized { width, height });
                return LRESULT(0);
            }
            WM_KEYDOWN | WM_SYSKEYDOWN => {
                let vk = wparam.0 & 0xFF;
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::KeyDown { vk });
                return LRESULT(0);
            }
            WM_KEYUP | WM_SYSKEYUP => {
                let vk = wparam.0 & 0xFF;
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::KeyUp { vk });
                return LRESULT(0);
            }
            WM_INPUT if state.cursor_mode.get() == CursorMode::Captured || state.cursor_mode.get().raw_menu() => {
                let mut packet = RAWINPUT::default();
                let mut size = size_of::<RAWINPUT>() as u32;
                let read = unsafe { GetRawInputData(
                    HRAWINPUT(lparam.0 as *mut _), RID_INPUT, Some((&mut packet as *mut RAWINPUT).cast()),
                    &mut size, size_of::<RAWINPUTHEADER>() as u32,
                ) };
                if read == size_of::<RAWINPUT>() as u32 && packet.header.dwType == RIM_TYPEMOUSE.0 {
                    let mouse = unsafe { packet.data.mouse };
                    if mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0 && (mouse.lLastX != 0 || mouse.lLastY != 0) {
                        state.events.lock().unwrap().push(WindowEvent::MouseDelta {
                            dx: mouse.lLastX as f32, dy: mouse.lLastY as f32,
                        });
                    }
                }
                // DefWindowProc releases the foreground raw-input packet.
            }
            WM_MOUSEMOVE => {
                if state.cursor_mode.get() == CursorMode::Captured {
                    return LRESULT(0);
                }
                let x = (lparam.0 as i16) as f32;
                let y = ((lparam.0 >> 16) as i16) as f32;
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseMove { x, y });
                return LRESULT(0);
            }
            WM_LBUTTONDOWN => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseDown {
                    button: MouseButton::Left,
                });
                return LRESULT(0);
            }
            WM_LBUTTONUP => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseUp {
                    button: MouseButton::Left,
                });
                return LRESULT(0);
            }
            WM_RBUTTONDOWN => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseDown {
                    button: MouseButton::Right,
                });
                return LRESULT(0);
            }
            WM_RBUTTONUP => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseUp {
                    button: MouseButton::Right,
                });
                return LRESULT(0);
            }
            WM_MBUTTONDOWN => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseDown {
                    button: MouseButton::Middle,
                });
                return LRESULT(0);
            }
            WM_MBUTTONUP => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseUp {
                    button: MouseButton::Middle,
                });
                return LRESULT(0);
            }
            WM_MOUSEWHEEL => {
                let delta = ((wparam.0 >> 16) as i16) as f32 / 120.0;
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::MouseWheel { delta });
                return LRESULT(0);
            }
            WM_SETFOCUS => {
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::FocusChanged(true));
                return LRESULT(0);
            }
            WM_KILLFOCUS => {
                state.release_clip();
                let mut guard = state.events.lock().unwrap();
                guard.push(WindowEvent::FocusChanged(false));
                return LRESULT(0);
            }
            _ => {}
        }
    }

    unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) }
}
