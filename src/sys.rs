//! Integrações com o sistema operacional (Windows e macOS): monitores,
//! notificações, iniciar com o sistema, janela flutuante e posição do cursor.
//! Em outros sistemas viram no-ops.

#[cfg(windows)]
use std::os::windows::process::CommandExt;
#[cfg(any(windows, target_os = "macos"))]
use std::process::Command;

/// Área útil (sem barra de tarefas / menu bar / Dock) de um monitor.
/// No Windows está em pixels físicos; no macOS já está em pontos lógicos.
#[derive(Clone, Copy, Debug)]
pub struct MonitorArea {
    pub left: f32,
    pub top: f32,
    pub right: f32,
    pub bottom: f32,
    pub primary: bool,
    pub physical: bool,
}

impl MonitorArea {
    pub fn to_rect(self, ppp: f32) -> eframe::egui::Rect {
        let scale = if self.physical { ppp } else { 1.0 };
        eframe::egui::Rect::from_min_max(
            eframe::egui::pos2(self.left / scale, self.top / scale),
            eframe::egui::pos2(self.right / scale, self.bottom / scale),
        )
    }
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
                left: mi.rcWork.left as f32,
                top: mi.rcWork.top as f32,
                right: mi.rcWork.right as f32,
                bottom: mi.rcWork.bottom as f32,
                primary: mi.dwFlags & 1 != 0,
                physical: true,
            });
        }
        1
    }

    let mut v: Vec<MonitorArea> = Vec::new();
    unsafe {
        EnumDisplayMonitors(std::ptr::null_mut(), std::ptr::null(), Some(cb), &mut v as *mut _ as LPARAM);
    }
    v.sort_by(|a, b| (!a.primary).cmp(&!b.primary).then_with(|| a.left.total_cmp(&b.left)));
    v
}

#[cfg(target_os = "macos")]
pub fn monitors() -> Vec<MonitorArea> {
    use objc2_app_kit::NSScreen;
    use objc2_foundation::MainThreadMarker;

    let Some(mtm) = MainThreadMarker::new() else {
        return Vec::new();
    };
    let screens = NSScreen::screens(mtm);
    let Some(primary) = screens.firstObject() else {
        return Vec::new();
    };
    let primary_h = primary.frame().size.height;

    let mut v: Vec<MonitorArea> = screens
        .iter()
        .enumerate()
        .map(|(i, screen)| {
            let vf = screen.visibleFrame();
            MonitorArea {
                left: vf.origin.x as f32,
                top: (primary_h - (vf.origin.y + vf.size.height)) as f32,
                right: (vf.origin.x + vf.size.width) as f32,
                bottom: (primary_h - vf.origin.y) as f32,
                primary: i == 0,
                physical: false,
            }
        })
        .collect();
    v.sort_by(|a, b| (!a.primary).cmp(&!b.primary).then_with(|| a.left.total_cmp(&b.left)));
    v
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn monitors() -> Vec<MonitorArea> {
    Vec::new()
}

/// Liga/desliga o clique passando pela janela trocando só WS_EX_TRANSPARENT. O MousePassthrough do winit
/// também tira e põe WS_EX_LAYERED, e cada troca dessa faz o Windows mostrar a janela em branco por um instante.
/// Também mantém WS_EX_NOACTIVATE (o winit reescreve o estilo): ganhar ou perder o foco no clique piscava em branco.
#[cfg(windows)]
pub fn set_click_through(frame: &eframe::Frame, on: bool) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GWL_EXSTYLE, GetWindowLongPtrW, SetWindowLongPtrW, WS_EX_NOACTIVATE, WS_EX_TRANSPARENT,
    };
    let Ok(handle) = frame.window_handle() else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
    // SAFETY: hwnd é a janela deste app, viva enquanto o frame existe.
    unsafe {
        let ex = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
        let t = WS_EX_TRANSPARENT as isize;
        let new = (if on { ex | t } else { ex & !t }) | WS_EX_NOACTIVATE as isize;
        if new != ex {
            SetWindowLongPtrW(hwnd, GWL_EXSTYLE, new);
        }
    }
}

#[cfg(not(windows))]
pub fn set_click_through(_: &eframe::Frame, _: bool) {}

/// Ajustes nativos da janela:
/// - Windows: remove a borda e o arredondamento do DWM (Windows 11).
/// - macOS: esconde o ícone no Dock (Accessory), remove sombra retangular,
///   garante fundo transparente e mantém a ilha sobre todos os Spaces e apps em tela cheia.
#[cfg(windows)]
pub fn configure_window(cc: &eframe::CreationContext<'_>) {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::Graphics::Dwm::{
        DWMWA_BORDER_COLOR, DWMWA_COLOR_NONE, DWMWA_NCRENDERING_POLICY, DWMWA_WINDOW_CORNER_PREFERENCE,
        DWMWCP_DONOTROUND, DwmSetWindowAttribute,
    };
    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::Win32(h) = handle.as_raw() else { return };
    let hwnd = h.hwnd.get() as *mut std::ffi::c_void;
    unsafe {
        let none = DWMWA_COLOR_NONE;
        DwmSetWindowAttribute(hwnd, DWMWA_BORDER_COLOR as u32, &none as *const _ as *const _, 4);
        let pref = DWMWCP_DONOTROUND;
        DwmSetWindowAttribute(hwnd, DWMWA_WINDOW_CORNER_PREFERENCE as u32, &pref as *const _ as *const _, 4);
        // desliga a renderização do frame não-cliente (DWMNCRP_DISABLED = 1): remove a sombra retangular
        let nc_disabled: i32 = 1;
        DwmSetWindowAttribute(hwnd, DWMWA_NCRENDERING_POLICY as u32, &nc_disabled as *const _ as *const _, 4);
    }
}

#[cfg(target_os = "macos")]
pub fn configure_window(cc: &eframe::CreationContext<'_>) {
    use objc2_app_kit::{
        NSApplication, NSApplicationActivationPolicy, NSColor, NSFloatingWindowLevel, NSView,
        NSWindowCollectionBehavior,
    };
    use objc2_foundation::MainThreadMarker;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};

    if let Some(mtm) = MainThreadMarker::new() {
        let app = NSApplication::sharedApplication(mtm);
        app.setActivationPolicy(NSApplicationActivationPolicy::Accessory);
    }

    let Ok(handle) = cc.window_handle() else { return };
    let RawWindowHandle::AppKit(h) = handle.as_raw() else { return };
    // SAFETY: `ns_view` é um ponteiro válido para NSView mantido pelo winit na main thread.
    let view = unsafe { &*(h.ns_view.as_ptr() as *const NSView) };
    let Some(window) = view.window() else { return };
    window.setOpaque(false);
    window.setBackgroundColor(Some(&NSColor::clearColor()));
    window.setHasShadow(false);
    window.setLevel(NSFloatingWindowLevel);
    window.setCollectionBehavior(
        NSWindowCollectionBehavior::CanJoinAllSpaces
            | NSWindowCollectionBehavior::FullScreenAuxiliary
            | NSWindowCollectionBehavior::Stationary
            | NSWindowCollectionBehavior::IgnoresCycle,
    );
    window.setMovableByWindowBackground(false);
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn configure_window(_: &eframe::CreationContext<'_>) {}

#[cfg(windows)]
fn hidden(cmd: &mut Command) -> &mut Command {
    cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    cmd
}

/// Notificação do sistema (toast no Windows, Notification Center no macOS). Roda em segundo plano.
#[cfg(windows)]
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

#[cfg(target_os = "macos")]
pub fn notify(title: &str, body: &str) {
    let title = title.to_string();
    let body = body.to_string();
    std::thread::spawn(move || {
        let _ = Command::new("osascript")
            .args([
                "-e",
                "on run argv",
                "-e",
                "display notification (item 2 of argv) with title (item 1 of argv)",
                "-e",
                "end run",
                "--",
                &title,
                &body,
            ])
            .status();
    });
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn notify(_title: &str, _body: &str) {}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
#[cfg(windows)]
const RUN_NAME: &str = "ClaudeIsland";

#[cfg(windows)]
pub fn autostart_enabled() -> bool {
    let mut c = Command::new("reg");
    c.args(["query", RUN_KEY, "/v", RUN_NAME]);
    hidden(&mut c).output().map(|o| o.status.success()).unwrap_or(false)
}

#[cfg(windows)]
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

#[cfg(target_os = "macos")]
fn launch_agent_path() -> Option<std::path::PathBuf> {
    let home = std::env::var_os("HOME")?;
    Some(std::path::PathBuf::from(home).join("Library/LaunchAgents/com.claude-island.app.plist"))
}

#[cfg(target_os = "macos")]
fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

#[cfg(target_os = "macos")]
pub fn autostart_enabled() -> bool {
    launch_agent_path().is_some_and(|p| p.exists())
}

#[cfg(target_os = "macos")]
pub fn set_autostart(on: bool) {
    let Some(path) = launch_agent_path() else { return };
    if on {
        let Ok(exe) = std::env::current_exe() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let exe_str = xml_escape(&exe.to_string_lossy());
        let plist = format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
             <!DOCTYPE plist PUBLIC \"-//Apple//DTD PLIST 1.0//EN\" \"http://www.apple.com/DTDs/PropertyList-1.0.dtd\">\n\
             <plist version=\"1.0\">\n\
             <dict>\n\
             \t<key>Label</key>\n\
             \t<string>com.claude-island.app</string>\n\
             \t<key>ProgramArguments</key>\n\
             \t<array>\n\
             \t\t<string>{exe_str}</string>\n\
             \t</array>\n\
             \t<key>RunAtLoad</key>\n\
             \t<true/>\n\
             \t<key>KeepAlive</key>\n\
             \t<false/>\n\
             </dict>\n\
             </plist>\n"
        );
        let _ = std::fs::write(path, plist);
    } else {
        let _ = std::fs::remove_file(path);
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn autostart_enabled() -> bool {
    false
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn set_autostart(_on: bool) {}

/// Posição global do cursor em pontos lógicos (origem no topo-esquerdo do monitor principal).
#[cfg(windows)]
pub fn cursor_pos(ppp: f32) -> Option<(f32, f32)> {
    use windows_sys::Win32::Foundation::POINT;
    use windows_sys::Win32::UI::WindowsAndMessaging::GetCursorPos;
    let mut p = POINT { x: 0, y: 0 };
    (unsafe { GetCursorPos(&mut p) } != 0).then_some((p.x as f32 / ppp, p.y as f32 / ppp))
}

#[cfg(target_os = "macos")]
pub fn cursor_pos(_ppp: f32) -> Option<(f32, f32)> {
    use objc2_app_kit::{NSEvent, NSScreen};
    use objc2_foundation::MainThreadMarker;

    let mtm = MainThreadMarker::new()?;
    let screens = NSScreen::screens(mtm);
    let primary = screens.firstObject()?;
    let primary_h = primary.frame().size.height;
    let loc = NSEvent::mouseLocation();
    Some((loc.x as f32, (primary_h - loc.y) as f32))
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn cursor_pos(_ppp: f32) -> Option<(f32, f32)> {
    None
}
