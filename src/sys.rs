//! Integrações com o Windows: monitores, notificações, iniciar com o sistema
//! e remoção da moldura do DWM. Em outros sistemas viram no-ops.

#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::Command;

/// Área útil (sem a barra de tarefas) de um monitor, em pixels físicos.
#[derive(Clone, Copy, Debug)]
pub struct MonitorArea {
    pub left: i32,
    pub top: i32,
    pub right: i32,
    pub bottom: i32,
    pub primary: bool,
}

#[cfg(windows)]
pub fn monitors() -> Vec<MonitorArea> {
    use windows_sys::Win32::Foundation::{LPARAM, RECT};
    use windows_sys::Win32::Graphics::Gdi::{EnumDisplayMonitors, GetMonitorInfoW, HDC, HMONITOR, MONITORINFO};

    unsafe extern "system" fn cb(h: HMONITOR, _: HDC, _: *mut RECT, lp: LPARAM) -> i32 {
        let out = unsafe { &mut *(lp as *mut Vec<MonitorArea>) };
        let mut mi: MONITORINFO = unsafe { std::mem::zeroed() };
        mi.cbSize = std::mem::size_of::<MONITORINFO>() as u32;
        if unsafe { GetMonitorInfoW(h, &mut mi) } != 0 {
            out.push(MonitorArea {
                left: mi.rcWork.left,
                top: mi.rcWork.top,
                right: mi.rcWork.right,
                bottom: mi.rcWork.bottom,
                primary: mi.dwFlags & 1 != 0,
            });
        }
        1
    }

    let mut v: Vec<MonitorArea> = Vec::new();
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut v as *mut _ as LPARAM);
    }
    v.sort_by_key(|m| (!m.primary, m.left));
    v
}

#[cfg(not(windows))]
pub fn monitors() -> Vec<MonitorArea> {
    Vec::new()
}

/// Remove a borda e o arredondamento que o Windows 11 aplica à janela.
#[cfg(windows)]
pub fn strip_dwm_frame(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_DONOTROUND,
        DwmSetWindowAttribute,
    };
    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
    unsafe {
        let none = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &none as *const _ as *const _, 4);
        let pref = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, 4);
    }
}

#[cfg(not(windows))]
pub fn strip_dwm_frame(_: &eframe::CreationContext<'_>) {}

fn hidden(cmd: &mut Command) -> &mut Command {
    #[cfg(windows)]
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Notificação do Windows (toast). Roda em segundo plano.
pub fn notify(title: &str, body: &str) {
    let esc = |s: &str| s.replace('\'', "''");
    let script = format!(
        "[Windows.UI.Notifications.ToastNotificationManager, Windows.UI.Notifications, ContentType = WindowsRuntime] | Out-Null; \
         $x = [Windows.UI.Notifications.ToastNotificationManager]::GetTemplateContent([Windows.UI.Notifications.ToastTemplateType]::ToastText02); \
         $t = $x.GetElementsByTagName('text'); \
         $t.Item(0).AppendChild($x.CreateTextNode('{}')) | Out-Null; \
         $t.Item(1).AppendChild($x.CreateTextNode('{}')) | Out-Null; \
         $n = [Windows.UI.Notifications.ToastNotification]::new($x); \
         [Windows.UI.Notifications.ToastNotificationManager]::CreateToastNotifier('{{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}}\\WindowsPowerShell\\v1.0\\powershell.exe').Show($n)",
        esc(title),
        esc(body)
    );
    std::thread::spawn(move || {
        let mut c = Command::new("powershell");
        c.args(["-NoProfile", "-NonInteractive", "-WindowStyle", "Hidden", "-Command", &script]);
        let _ = hidden(&mut c).status();
    });
}

const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_NAME: &str = "ClaudeIsland";

pub fn autostart_enabled() -> bool {
    let mut c = Command::new("reg");
    c.args(["query", RUN_KEY, "/v", RUN_NAME]);
    hidden(&mut c).output().map(|o| o.status.success()).unwrap_or(false)
}

pub fn set_autostart(on: bool) {
    let mut c = Command::new("reg");
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        c.args(["add", RUN_KEY, "/v", RUN_NAME, "/t", "REG_SZ", "/d"])
            .arg(format!("\"{}\"", exe.display()))
            .arg("/f");
    } else {
        c.args(["delete", RUN_KEY, "/v", RUN_NAME, "/f"]);
    }
    let _ = hidden(&mut c).output();
}

/// Posição global do cursor em pixels físicos.
#[cfg(windows)]
pub fn cursor_pos() -> Option<(i32, i32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x, p.y))
}

#[cfg(not(windows))]
pub fn cursor_pos() -> Option<(i32, i32)> {
    None
}
