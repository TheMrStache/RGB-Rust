use crate::fan::FanConfig;
use crate::lighting::{LightingConfig, LightingMode};
use crate::presets::{PresetsFile, default_presets_path};
use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
#[cfg(windows)]
use std::sync::OnceLock;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};
#[cfg(windows)]
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    CallWindowProcW, GWLP_WNDPROC, PostMessageW, SetWindowLongPtrW, WM_CLOSE, WM_POWERBROADCAST,
    WNDPROC,
};

#[cfg(windows)]
#[repr(C)]
struct WinRect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[cfg(windows)]
unsafe extern "system" {
    fn ShowWindow(hwnd: isize, n_cmd_show: i32) -> i32;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn GetWindowRect(hwnd: isize, lp_rect: *mut WinRect) -> i32;
    fn GetSystemMetrics(n_index: i32) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        hwnd_insert_after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        u_flags: u32,
    ) -> i32;
}

#[cfg(windows)]
pub fn is_win32_window_visible(hwnd: isize) -> bool {
    if hwnd == 0 {
        return true;
    }
    unsafe { IsWindowVisible(hwnd) != 0 && IsIconic(hwnd) == 0 }
}

#[cfg(not(windows))]
pub fn is_win32_window_visible(_hwnd: isize) -> bool {
    true
}

#[cfg(windows)]
pub fn hide_win32_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SW_HIDE: i32 = 0;
    unsafe {
        let _ = ShowWindow(hwnd, SW_HIDE);
    }
}

#[cfg(not(windows))]
pub fn hide_win32_window(_hwnd: isize) {}

#[cfg(windows)]
pub fn post_win32_close(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    let hwnd_win = HWND(hwnd as *mut std::ffi::c_void);
    unsafe {
        let _ = PostMessageW(Some(hwnd_win), WM_CLOSE, WPARAM(0), LPARAM(0));
    }
}

#[cfg(not(windows))]
pub fn post_win32_close(_hwnd: isize) {}

#[cfg(windows)]
pub fn show_win32_window(hwnd: isize) {
    if hwnd == 0 {
        return;
    }
    const SW_SHOW: i32 = 5;
    const SW_RESTORE: i32 = 9;
    const SM_CXSCREEN: i32 = 0;
    const SM_CYSCREEN: i32 = 1;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    unsafe {
        let mut rect = WinRect {
            left: 0,
            top: 0,
            right: 0,
            bottom: 0,
        };
        if GetWindowRect(hwnd, &mut rect) != 0 && (rect.left < -10_000 || rect.top < -10_000) {
            let win_w = (rect.right - rect.left).max(940);
            let win_h = (rect.bottom - rect.top).max(640);
            let scr_w = GetSystemMetrics(SM_CXSCREEN).max(win_w);
            let scr_h = GetSystemMetrics(SM_CYSCREEN).max(win_h);
            let x = ((scr_w - win_w) / 2).max(0);
            let y = ((scr_h - win_h) / 2).max(0);
            let _ = SetWindowPos(
                hwnd,
                0,
                x,
                y,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        let _ = ShowWindow(hwnd, SW_RESTORE);
        let _ = ShowWindow(hwnd, SW_SHOW);
        let _ = SetForegroundWindow(hwnd);
    }
}

#[cfg(not(windows))]
pub fn show_win32_window(_hwnd: isize) {}

#[cfg(windows)]
type PowerCallback = Arc<dyn Fn(bool) + Send + Sync>;

#[cfg(windows)]
static POWER_HOOK: OnceLock<(isize, PowerCallback)> = OnceLock::new();

#[cfg(windows)]
unsafe extern "system" fn power_wndproc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    const PBT_APMSUSPEND: usize = 0x0004;
    const PBT_APMRESUMESUSPEND: usize = 0x0007;
    const PBT_APMRESUMEAUTOMATIC: usize = 0x0012;

    if msg == WM_POWERBROADCAST
        && let Some((_, cb)) = POWER_HOOK.get()
    {
        match wparam.0 {
            PBT_APMSUSPEND => cb(true),
            PBT_APMRESUMESUSPEND | PBT_APMRESUMEAUTOMATIC => cb(false),
            _ => {}
        }
    }

    if let Some((orig, _)) = POWER_HOOK.get() {
        let orig_proc: WNDPROC = unsafe { std::mem::transmute(*orig) };
        return unsafe { CallWindowProcW(orig_proc, hwnd, msg, wparam, lparam) };
    }
    LRESULT(0)
}

#[cfg(windows)]
pub fn install_power_monitor(hwnd: isize, on_power: Arc<dyn Fn(bool) + Send + Sync>) {
    if hwnd == 0 || POWER_HOOK.get().is_some() {
        return;
    }
    let hwnd_win = HWND(hwnd as *mut std::ffi::c_void);
    let new_proc = power_wndproc as *const () as isize;
    let prev = unsafe { SetWindowLongPtrW(hwnd_win, GWLP_WNDPROC, new_proc) };
    if prev != 0 {
        let _ = POWER_HOOK.set((prev, on_power));
    }
}

#[cfg(not(windows))]
pub fn install_power_monitor(_hwnd: isize, _on_power: Arc<dyn Fn(bool) + Send + Sync>) {}

pub fn extract_hwnd(cc: &eframe::CreationContext<'_>) -> isize {
    let Ok(handle) = cc.window_handle() else {
        return 0;
    };
    match handle.as_raw() {
        RawWindowHandle::Win32(h) => h.hwnd.get(),
        _ => 0,
    }
}

pub struct TrayController {
    _tray: TrayIcon,
    pub pending_config: Arc<Mutex<Option<(LightingConfig, String)>>>,
    pub pending_fan: Arc<Mutex<Option<(String, String)>>>,
    pub show_requested: Arc<AtomicBool>,
    pub quit_requested: Arc<AtomicBool>,
}

impl TrayController {
    pub fn init(
        ctx: egui::Context,
        hwnd: isize,
        on_apply_rgb: Arc<dyn Fn(&LightingConfig) + Send + Sync>,
        on_apply_fan: Arc<dyn Fn(&FanConfig) + Send + Sync>,
    ) -> Result<Self, String> {
        let icon = build_tray_icon()?;
        let menu = Menu::new();

        let item_show = MenuItem::new("Show AlienRGB Rust", true, None);
        let item_cyber = MenuItem::new("Scene: Cyberpunk", true, None);
        let item_aurora = MenuItem::new("Scene: Northern Lights", true, None);
        let item_ice = MenuItem::new("Scene: Ice Storm", true, None);
        let item_solar = MenuItem::new("Scene: Solar Flare", true, None);
        let item_off = MenuItem::new("Lights Off", true, None);
        let item_fan_quiet = MenuItem::new("Fan: Quiet", true, None);
        let item_fan_balanced = MenuItem::new("Fan: Balanced", true, None);
        let item_fan_perf = MenuItem::new("Fan: Performance", true, None);
        let item_fan_max = MenuItem::new("Fan: Max Cool", true, None);
        let item_quit = MenuItem::new("Quit", true, None);

        let show_id = item_show.id().clone();
        let cyber_id = item_cyber.id().clone();
        let aurora_id = item_aurora.id().clone();
        let ice_id = item_ice.id().clone();
        let solar_id = item_solar.id().clone();
        let off_id = item_off.id().clone();
        let fan_quiet_id = item_fan_quiet.id().clone();
        let fan_balanced_id = item_fan_balanced.id().clone();
        let fan_perf_id = item_fan_perf.id().clone();
        let fan_max_id = item_fan_max.id().clone();
        let quit_id = item_quit.id().clone();

        menu.append(&item_show).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_cyber).map_err(|e| e.to_string())?;
        menu.append(&item_aurora).map_err(|e| e.to_string())?;
        menu.append(&item_ice).map_err(|e| e.to_string())?;
        menu.append(&item_solar).map_err(|e| e.to_string())?;
        menu.append(&item_off).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_fan_quiet).map_err(|e| e.to_string())?;
        menu.append(&item_fan_balanced).map_err(|e| e.to_string())?;
        menu.append(&item_fan_perf).map_err(|e| e.to_string())?;
        menu.append(&item_fan_max).map_err(|e| e.to_string())?;
        menu.append(&PredefinedMenuItem::separator())
            .map_err(|e| e.to_string())?;
        menu.append(&item_quit).map_err(|e| e.to_string())?;

        let tray = TrayIconBuilder::new()
            .with_menu(Box::new(menu))
            .with_tooltip(concat!("AlienRGB Rust v", env!("CARGO_PKG_VERSION")))
            .with_icon(icon)
            .build()
            .map_err(|e| format!("Failed to create tray icon: {e}"))?;
        tray.set_show_menu_on_left_click(false);

        let pending_config: Arc<Mutex<Option<(LightingConfig, String)>>> =
            Arc::new(Mutex::new(None));
        let pending_fan: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
        let show_requested = Arc::new(AtomicBool::new(false));
        let quit_requested = Arc::new(AtomicBool::new(false));

        let ctx_icon = ctx.clone();
        let show_icon = Arc::clone(&show_requested);
        TrayIconEvent::set_event_handler(Some(move |event| {
            let show = matches!(
                event,
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } | TrayIconEvent::DoubleClick {
                    button: MouseButton::Left,
                    ..
                }
            );
            if show {
                show_icon.store(true, Ordering::SeqCst);
                show_win32_window(hwnd);
                ctx_icon.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx_icon.request_repaint();
            }
        }));

        let pending_menu = Arc::clone(&pending_config);
        let pending_fan_menu = Arc::clone(&pending_fan);
        let show_menu = Arc::clone(&show_requested);
        let quit_menu = Arc::clone(&quit_requested);
        MenuEvent::set_event_handler(Some(Arc::new(move |event: MenuEvent| {
            if event.id == show_id {
                show_menu.store(true, Ordering::SeqCst);
                show_win32_window(hwnd);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
                ctx.request_repaint();
                return;
            }
            if event.id == quit_id {
                quit_menu.store(true, Ordering::SeqCst);
                post_win32_close(hwnd);
                ctx.request_repaint();
                return;
            }

            let fan_profile = if event.id == fan_quiet_id {
                Some("Quiet")
            } else if event.id == fan_balanced_id {
                Some("Balanced")
            } else if event.id == fan_perf_id {
                Some("Performance")
            } else if event.id == fan_max_id {
                Some("Max Cool")
            } else {
                None
            };

            let path = default_presets_path();
            if let Some(profile) = fan_profile {
                if let Ok(mut pf) = PresetsFile::load_or_create(&path) {
                    pf.fan.ensure_builtins();
                    if pf.fan.select_profile(profile).is_ok() {
                        on_apply_fan(&pf.fan);
                        let _ = pf.save(&path);
                        *pending_fan_menu.lock().unwrap() = Some((
                            profile.to_string(),
                            format!("Fan profile -> {profile} (tray)"),
                        ));
                        ctx.request_repaint();
                    }
                }
                return;
            }

            let preset_name = if event.id == cyber_id {
                Some("Cyberpunk")
            } else if event.id == aurora_id {
                Some("Northern Lights")
            } else if event.id == ice_id {
                Some("Ice Storm")
            } else if event.id == solar_id {
                Some("Solar Flare")
            } else {
                None
            };

            if let Ok(mut pf) = PresetsFile::load_or_create(&path) {
                let updated = if let Some(name) = preset_name {
                    pf.get_preset_preserving_hardware(name)
                        .ok()
                        .map(|cfg| (cfg, format!("Applied '{name}' from tray")))
                } else if event.id == off_id {
                    let mut cfg = pf.current_config();
                    cfg.mode = LightingMode::Off;
                    Some((cfg, "Turned lights off from tray".to_string()))
                } else {
                    None
                };

                if let Some((cfg, msg)) = updated {
                    on_apply_rgb(&cfg);
                    pf.set_state(&cfg);
                    let _ = pf.save(&path);
                    *pending_menu.lock().unwrap() = Some((cfg, msg));
                    ctx.request_repaint();
                }
            }
        })));

        Ok(Self {
            _tray: tray,
            pending_config,
            pending_fan,
            show_requested,
            quit_requested,
        })
    }
}

const TRAY_ICON_PNG: &[u8] = include_bytes!("../assets/alienrgb_32.png");

/// Decodes an embedded RGBA PNG into raw `(rgba_bytes, width, height)`.
pub fn decode_png_rgba(bytes: &[u8]) -> Result<(Vec<u8>, u32, u32), String> {
    let mut decoder = png::Decoder::new(std::io::Cursor::new(bytes));
    decoder.set_transformations(png::Transformations::EXPAND | png::Transformations::ALPHA);
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("Failed to read PNG header: {e}"))?;
    let mut buf = vec![0u8; reader.output_buffer_size().unwrap_or(0)];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("Failed to decode PNG frame: {e}"))?;
    let rgba = match info.color_type {
        png::ColorType::Rgba => buf[..info.buffer_size()].to_vec(),
        png::ColorType::Rgb => buf[..info.buffer_size()]
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2], 255])
            .collect(),
        other => {
            return Err(format!("Unsupported PNG color type for icon: {other:?}"));
        }
    };
    Ok((rgba, info.width, info.height))
}

fn build_tray_icon() -> Result<Icon, String> {
    let (rgba, width, height) = decode_png_rgba(TRAY_ICON_PNG)?;
    Icon::from_rgba(rgba, width, height).map_err(|e| format!("Failed to construct tray icon: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_embedded_32px_tray_png_as_rgba() {
        let (rgba, w, h) = decode_png_rgba(TRAY_ICON_PNG).unwrap();
        assert_eq!((w, h), (32, 32));
        assert_eq!(rgba.len(), 32 * 32 * 4);
        assert_eq!(rgba[3], 0, "Outer corner pixel should be transparent");
    }
}
