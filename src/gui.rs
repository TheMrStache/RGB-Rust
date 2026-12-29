use crate::chassis_3d::{HologramProps, PreviewAngle, draw_chassis_hologram};
use crate::fan::{
    CurvePoint, FanConfig, FanProfileKind, FanStatus, FanTelemetry, FanWorker,
    SENSOR_ID_NVIDIA_GPU, evaluate_curve, evaluate_fan_target_boost_with_smoothing,
    import_alienfan_from_registry, sensor_display_name,
};
use crate::lighting::{
    ApiVersion, AwccServiceStatus, CREATE_NO_WINDOW, ElcConfig, GradientStyle, LightingBackend,
    LightingCapabilities, LightingConfig, LightingMode, MAX_ZONES, RgbColor, ZONE_POWER,
    detect_awcc_processes, open_best_backend, query_awcc_service, sample_gradient,
    set_awcc_service_disabled,
};
use crate::presets::{
    AppTheme, PresetsFile, default_presets_path, is_startup_enabled, pick_profile_file,
    set_startup_enabled,
};
use crate::tray::{
    TrayController, decode_png_rgba, extract_hwnd, hide_win32_window, install_power_monitor,
    is_win32_window_visible, show_win32_window,
};
use eframe::egui::emath::easing;
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Stroke, StrokeKind, Vec2};
use hidapi::HidApi;
use std::path::PathBuf;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const STATUS_GREEN: Color32 = Color32::from_rgb(74, 222, 128);
const STATUS_RED: Color32 = Color32::from_rgb(248, 113, 113);
const WARN_AMBER: Color32 = Color32::from_rgb(251, 191, 36);

const STREAM_FRAME_MIN_INTERVAL: Duration = crate::lighting::apiv4::STREAM_FRAME_CADENCE;
const TEST_FLASH_DURATION: Duration = Duration::from_millis(1100);
const RECONNECT_BACKOFF: Duration = Duration::from_millis(1500);
const AWCC_POLL_INTERVAL: Duration = Duration::from_secs(20);
const ANIM_SPEED: f32 = 0.15;
const APP_ICON_PNG: &[u8] = include_bytes!("../assets/alienrgb_256.png");

fn display_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("display".into()))
}

fn display_italic_font(size: f32) -> egui::FontId {
    egui::FontId::new(size, egui::FontFamily::Name("display_italic".into()))
}

#[derive(Clone, Copy)]
struct ThemePalette {
    is_light: bool,
    is_transparent: bool,
    bg: Color32,
    rail: Color32,
    card: Color32,
    surface: Color32,
    surface_hover: Color32,
    border: Color32,
    border_hover: Color32,
    accent: Color32,
    accent_top: Color32,
    accent_hover: Color32,
    accent_fg: Color32,
    accent_bg: Color32,
    text_primary: Color32,
    text_muted: Color32,
    text_dim: Color32,
}

impl AppTheme {
    fn palette(self) -> ThemePalette {
        match self {
            Self::EmberDark => ThemePalette {
                is_light: false,
                is_transparent: false,
                bg: Color32::from_rgb(17, 18, 22),
                rail: Color32::from_rgba_unmultiplied(20, 21, 25, 244),
                card: Color32::from_rgba_unmultiplied(26, 27, 31, 232),
                surface: Color32::from_rgba_unmultiplied(34, 35, 40, 226),
                surface_hover: Color32::from_rgba_unmultiplied(46, 48, 56, 238),
                border: Color32::from_rgba_unmultiplied(255, 255, 255, 24),
                border_hover: Color32::from_rgba_unmultiplied(255, 255, 255, 46),
                accent: Color32::from_rgb(249, 115, 22),
                accent_top: Color32::from_rgb(253, 186, 116),
                accent_hover: Color32::from_rgb(251, 146, 60),
                accent_fg: Color32::from_rgb(20, 9, 0),
                accent_bg: Color32::from_rgba_unmultiplied(249, 115, 22, 34),
                text_primary: Color32::from_rgb(245, 245, 247),
                text_muted: Color32::from_rgb(161, 161, 170),
                text_dim: Color32::from_rgb(113, 113, 122),
            },
            Self::ObsidianNeon => ThemePalette {
                is_light: false,
                is_transparent: false,
                bg: Color32::from_rgb(9, 11, 16),
                rail: Color32::from_rgb(12, 15, 22),
                card: Color32::from_rgb(18, 22, 34),
                surface: Color32::from_rgb(25, 31, 46),
                surface_hover: Color32::from_rgb(33, 41, 60),
                border: Color32::from_rgb(38, 46, 68),
                border_hover: Color32::from_rgb(58, 72, 104),
                accent: Color32::from_rgb(0, 212, 255),
                accent_top: Color32::from_rgb(90, 230, 255),
                accent_hover: Color32::from_rgb(72, 228, 255),
                accent_fg: Color32::from_rgb(4, 18, 24),
                accent_bg: Color32::from_rgb(14, 44, 62),
                text_primary: Color32::from_rgb(238, 243, 252),
                text_muted: Color32::from_rgb(146, 158, 180),
                text_dim: Color32::from_rgb(92, 104, 126),
            },
            Self::TransparentGlass => ThemePalette {
                is_light: false,
                is_transparent: true,
                bg: Color32::from_rgba_unmultiplied(11, 15, 24, 165),
                rail: Color32::from_rgba_unmultiplied(10, 14, 22, 198),
                card: Color32::from_rgba_unmultiplied(18, 24, 38, 188),
                surface: Color32::from_rgba_unmultiplied(28, 38, 58, 204),
                surface_hover: Color32::from_rgba_unmultiplied(38, 50, 74, 220),
                border: Color32::from_rgba_unmultiplied(0, 212, 255, 78),
                border_hover: Color32::from_rgba_unmultiplied(0, 212, 255, 145),
                accent: Color32::from_rgb(0, 212, 255),
                accent_top: Color32::from_rgb(90, 230, 255),
                accent_hover: Color32::from_rgb(80, 228, 255),
                accent_fg: Color32::from_rgb(4, 18, 24),
                accent_bg: Color32::from_rgba_unmultiplied(0, 170, 215, 58),
                text_primary: Color32::from_rgb(245, 248, 255),
                text_muted: Color32::from_rgb(184, 200, 224),
                text_dim: Color32::from_rgb(126, 146, 178),
            },
            Self::CleanLight => ThemePalette {
                is_light: true,
                is_transparent: false,
                bg: Color32::from_rgb(247, 246, 243),
                rail: Color32::from_rgb(253, 253, 252),
                card: Color32::from_rgb(253, 253, 252),
                surface: Color32::from_rgb(239, 237, 232),
                surface_hover: Color32::from_rgb(229, 226, 219),
                border: Color32::from_rgb(222, 219, 212),
                border_hover: Color32::from_rgb(181, 176, 166),
                accent: Color32::from_rgb(0, 119, 255),
                accent_top: Color32::from_rgb(66, 154, 255),
                accent_hover: Color32::from_rgb(38, 142, 255),
                accent_fg: Color32::WHITE,
                accent_bg: Color32::from_rgb(222, 238, 255),
                text_primary: Color32::from_rgb(20, 20, 19),
                text_muted: Color32::from_rgb(82, 80, 76),
                text_dim: Color32::from_rgb(130, 127, 120),
            },
            Self::CrimsonCore => ThemePalette {
                is_light: false,
                is_transparent: false,
                bg: Color32::from_rgb(18, 10, 13),
                rail: Color32::from_rgb(28, 16, 21),
                card: Color32::from_rgb(28, 16, 21),
                surface: Color32::from_rgb(40, 23, 30),
                surface_hover: Color32::from_rgb(54, 32, 41),
                border: Color32::from_rgb(71, 42, 54),
                border_hover: Color32::from_rgb(117, 67, 86),
                accent: Color32::from_rgb(255, 77, 141),
                accent_top: Color32::from_rgb(255, 132, 176),
                accent_hover: Color32::from_rgb(255, 108, 160),
                accent_fg: Color32::from_rgb(22, 5, 16),
                accent_bg: Color32::from_rgb(66, 18, 34),
                text_primary: Color32::from_rgb(255, 246, 251),
                text_muted: Color32::from_rgb(196, 177, 216),
                text_dim: Color32::from_rgb(135, 113, 161),
            },
        }
    }
}

#[cfg(windows)]
fn apply_glass_backdrop(hwnd: isize, enable: bool) {
    if hwnd == 0 {
        return;
    }
    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: isize,
            dw_attribute: u32,
            pv_attribute: *const u32,
            cb_attribute: u32,
        ) -> i32;
    }
    const DWMWA_SYSTEMBACKDROP_TYPE: u32 = 38;
    const DWMSBT_NONE: u32 = 1;
    const DWMSBT_TRANSIENTWINDOW: u32 = 3;
    let backdrop = if enable {
        DWMSBT_TRANSIENTWINDOW
    } else {
        DWMSBT_NONE
    };
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_SYSTEMBACKDROP_TYPE,
            &backdrop as *const u32,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(windows))]
fn apply_glass_backdrop(_hwnd: isize, _enable: bool) {}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PrimaryTab {
    Studio,
    Scenes,
    Fans,
    System,
    Settings,
}

impl PrimaryTab {
    const ALL: [(Self, &str); 5] = [
        (Self::Studio, "STUDIO"),
        (Self::Scenes, "SCENES"),
        (Self::Fans, "FANS"),
        (Self::System, "SYSTEM"),
        (Self::Settings, "SETTINGS"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum StudioSub {
    Lighting,
    Gradient,
    Zones,
}

impl StudioSub {
    const ALL: [(Self, &str); 3] = [
        (Self::Lighting, "Lighting"),
        (Self::Gradient, "Gradient"),
        (Self::Zones, "Zones & Scanner"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FansSub {
    Curves,
    Profiles,
    Sensors,
}

impl FansSub {
    const ALL: [(Self, &str); 3] = [
        (Self::Curves, "Curves"),
        (Self::Profiles, "Profiles"),
        (Self::Sensors, "Sensors"),
    ];
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsSub {
    Appearance,
    Startup,
    Hardware,
}

impl SettingsSub {
    const ALL: [(Self, &str); 3] = [
        (Self::Appearance, "Appearance"),
        (Self::Startup, "Startup & Tray"),
        (Self::Hardware, "Hardware"),
    ];
}

#[derive(Clone, PartialEq, Eq)]
enum ConnectionStatus {
    Connecting,
    Connected {
        caps: LightingCapabilities,
        elc: Option<ElcConfig>,
        fw: Option<(u8, u8, u8)>,
    },
    AwccBlocked(String),
    SafeHalted(String),
    Disconnected(String),
}

impl ConnectionStatus {
    fn connected_caps(&self) -> Option<&LightingCapabilities> {
        match self {
            Self::Connected { caps, .. } => Some(caps),
            _ => None,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PendingUpdate {
    None,
    DimOnly,
    FullConfig,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum HardwareActionKind {
    SaveNvm,
    FixPowerSlot,
    ResetNvm,
}

struct WorkerShared {
    config: LightingConfig,
    pending: PendingUpdate,
    test_zone: Option<u8>,
    hw_action: Option<HardwareActionKind>,
    hardware_only_sync: bool,
    suspended: bool,
    force_reopen: bool,
    stop: bool,
}

struct HidWorker {
    shared: Arc<(Mutex<WorkerShared>, Condvar)>,
    status: Arc<Mutex<ConnectionStatus>>,
    hw_notice: Arc<Mutex<Option<(String, bool)>>>,
    start_time: Instant,
    handle: Mutex<Option<thread::JoinHandle<()>>>,
}

impl HidWorker {
    fn spawn(
        ctx: egui::Context,
        initial: LightingConfig,
        hardware_only_sync: bool,
        start_time: Instant,
        win_visible: Arc<AtomicBool>,
    ) -> Self {
        let shared = Arc::new((
            Mutex::new(WorkerShared {
                config: initial,
                pending: PendingUpdate::FullConfig,
                test_zone: None,
                hw_action: None,
                hardware_only_sync,
                suspended: false,
                force_reopen: false,
                stop: false,
            }),
            Condvar::new(),
        ));
        let status = Arc::new(Mutex::new(ConnectionStatus::Connecting));
        let hw_notice = Arc::new(Mutex::new(None));

        let shared_bg = Arc::clone(&shared);
        let status_bg = Arc::clone(&status);
        let hw_bg = Arc::clone(&hw_notice);

        let handle = thread::spawn(move || {
            let mut api = HidApi::new().ok();
            let mut controller: Option<Box<dyn LightingBackend>> = None;
            let mut last_open_attempt = Instant::now() - RECONNECT_BACKOFF;
            let mut last_awcc_check: Option<Instant> = None;
            let mut cached_awcc: Vec<&'static str> = Vec::new();
            let mut stream_initialized = false;
            let mut ctrl_uses_stream = false;
            let mut halted = false;

            let refresh_awcc =
                |force: bool, last_check: &mut Option<Instant>, cached: &mut Vec<&'static str>| {
                    if force
                        || last_check
                            .map(|t| t.elapsed() >= AWCC_POLL_INTERVAL)
                            .unwrap_or(true)
                    {
                        *cached = detect_awcc_processes();
                        *last_check = Some(Instant::now());
                    }
                };

            let maybe_repaint = || {
                if win_visible.load(Ordering::Relaxed) {
                    ctx.request_repaint();
                }
            };

            loop {
                let (should_suspend, should_reopen) = {
                    let g = shared_bg.0.lock().unwrap();
                    (g.suspended, g.force_reopen)
                };
                if should_suspend || should_reopen {
                    controller = None;
                    stream_initialized = false;
                    ctrl_uses_stream = false;
                    if should_reopen && !should_suspend {
                        shared_bg.0.lock().unwrap().force_reopen = false;
                        halted = false;
                        thread::sleep(Duration::from_millis(1500));
                        last_open_attempt = Instant::now() - RECONNECT_BACKOFF;
                        *status_bg.lock().unwrap() = ConnectionStatus::Connecting;
                        maybe_repaint();
                    }
                }

                let (mut cfg, pending, test_zone, hw_action, hw_only, should_stop) = {
                    let (lock, cvar) = &*shared_bg;
                    let mut guard = lock.lock().unwrap();
                    while !guard.stop
                        && (guard.suspended
                            || (halted && !guard.force_reopen)
                            || (guard.pending == PendingUpdate::None
                                && guard.test_zone.is_none()
                                && guard.hw_action.is_none()
                                && (guard.hardware_only_sync
                                    || !ctrl_uses_stream
                                    || guard.config.mode == LightingMode::Off)))
                    {
                        guard = cvar.wait(guard).unwrap();
                    }
                    if guard.stop {
                        return;
                    }
                    if guard.suspended {
                        continue;
                    }
                    let cfg = guard.config.clone();
                    let pending = guard.pending;
                    let tz = guard.test_zone.take();
                    let ha = guard.hw_action.take();
                    let hw_only = guard.hardware_only_sync;
                    guard.pending = PendingUpdate::None;
                    (cfg, pending, tz, ha, hw_only, guard.stop)
                };

                if should_stop {
                    return;
                }

                let post_wait_reopen = {
                    let mut g = shared_bg.0.lock().unwrap();
                    let r = g.force_reopen;
                    g.force_reopen = false;
                    r
                };
                if post_wait_reopen {
                    controller = None;
                    stream_initialized = false;
                    ctrl_uses_stream = false;
                    halted = false;
                    last_open_attempt = Instant::now() - RECONNECT_BACKOFF;
                    *status_bg.lock().unwrap() = ConnectionStatus::Connecting;
                    maybe_repaint();
                }
                if halted {
                    continue;
                }

                if controller.is_none() && last_open_attempt.elapsed() >= RECONNECT_BACKOFF {
                    last_open_attempt = Instant::now();
                    // Scan for competing apps BEFORE opening any HID handle.
                    refresh_awcc(true, &mut last_awcc_check, &mut cached_awcc);
                    if !cached_awcc.is_empty() {
                        *status_bg.lock().unwrap() = ConnectionStatus::AwccBlocked(format!(
                            "Competing app active ({})",
                            cached_awcc.join(", ")
                        ));
                    } else {
                        if api.is_none() {
                            api = HidApi::new().ok();
                        } else if let Some(ref mut a) = api {
                            let _ = a.refresh_devices();
                        }

                        if let Some(ref a) = api {
                            match open_best_backend(a) {
                                Ok(ctrl) => {
                                    let caps = ctrl.capabilities();
                                    let elc = ctrl.elc_config();
                                    let fw = ctrl.firmware_version();
                                    ctrl_uses_stream = !hw_only && ctrl.uses_stream_engine(&cfg);
                                    controller = Some(ctrl);
                                    stream_initialized = false;
                                    *status_bg.lock().unwrap() =
                                        ConnectionStatus::Connected { caps, elc, fw };
                                }
                                Err(err) => {
                                    *status_bg.lock().unwrap() =
                                        ConnectionStatus::Disconnected(err);
                                }
                            }
                        } else {
                            *status_bg.lock().unwrap() =
                                ConnectionStatus::Disconnected("HID API unavailable".to_string());
                        }
                    }
                    maybe_repaint();
                }

                let frame_start = Instant::now();
                if let Some(ref ctrl) = controller {
                    refresh_awcc(false, &mut last_awcc_check, &mut cached_awcc);
                    if !cached_awcc.is_empty() {
                        controller = None;
                        stream_initialized = false;
                        ctrl_uses_stream = false;
                        *status_bg.lock().unwrap() = ConnectionStatus::AwccBlocked(format!(
                            "Competing app active ({})",
                            cached_awcc.join(", ")
                        ));
                        maybe_repaint();
                        continue;
                    }

                    cfg.hardware_only_sync = hw_only;
                    let use_stream = !hw_only && ctrl.uses_stream_engine(&cfg);
                    ctrl_uses_stream = use_stream;
                    let res = if let Some(action) = hw_action {
                        stream_initialized = false;
                        let r = match action {
                            HardwareActionKind::SaveNvm => {
                                let r = ctrl.save_to_hardware(&cfg);
                                *hw_bg.lock().unwrap() = Some(match &r {
                                    Ok(()) => (
                                        "Saved current lighting to PC (0x0061 + safe 0x005C)."
                                            .to_string(),
                                        false,
                                    ),
                                    Err(e) => (e.clone(), true),
                                });
                                r
                            }
                            HardwareActionKind::FixPowerSlot => {
                                let r = ctrl
                                    .rebind_power_slot_to_zone0(cfg.colors[ZONE_POWER as usize])
                                    .and_then(|()| {
                                        if use_stream {
                                            ctrl.begin_stream_mode(&cfg)?;
                                            stream_initialized = true;
                                            ctrl.apply_stream_frame_live(&cfg, start_time)
                                        } else {
                                            ctrl.apply_hardware_config(&cfg)
                                        }
                                    });
                                *hw_bg.lock().unwrap() = Some(match &r {
                                    Ok(()) => ("Fixed lighting power slot.".to_string(), false),
                                    Err(e) => (e.clone(), true),
                                });
                                r
                            }
                            HardwareActionKind::ResetNvm => {
                                let r = ctrl.reset_hardware_state(cfg.colors[ZONE_POWER as usize]);
                                *hw_bg.lock().unwrap() = Some(match &r {
                                    Ok(()) => (
                                        "Restored default Alienware Blue lighting in PC memory."
                                            .to_string(),
                                        false,
                                    ),
                                    Err(e) => (e.clone(), true),
                                });
                                r
                            }
                        };
                        maybe_repaint();
                        r
                    } else if let Some(zone) = test_zone {
                        stream_initialized = false;
                        let r = ctrl.set_test_zone_color(zone, RgbColor::TEST_GREEN);
                        if let Err(ref e) = r {
                            *hw_bg.lock().unwrap() = Some((e.clone(), true));
                            maybe_repaint();
                        }
                        r
                    } else if pending == PendingUpdate::DimOnly && cfg.mode != LightingMode::Off {
                        ctrl.apply_dim_all_zones(cfg.hardware_dim_percent())
                    } else if use_stream {
                        let init_res =
                            if !stream_initialized || pending == PendingUpdate::FullConfig {
                                let r = ctrl.begin_stream_mode(&cfg);
                                if r.is_ok() {
                                    stream_initialized = true;
                                }
                                r
                            } else {
                                Ok(())
                            };
                        match init_res {
                            Ok(()) => ctrl.apply_stream_frame_live(&cfg, start_time),
                            Err(e) => Err(e),
                        }
                    } else {
                        stream_initialized = false;
                        ctrl.apply_hardware_config(&cfg)
                    };

                    match res {
                        Ok(()) => {
                            let next = ConnectionStatus::Connected {
                                caps: ctrl.capabilities(),
                                elc: ctrl.elc_config(),
                                fw: ctrl.firmware_version(),
                            };
                            let mut st = status_bg.lock().unwrap();
                            if *st != next {
                                *st = next;
                                maybe_repaint();
                            }
                        }
                        Err(err) if err.contains("returned 0xFF") => {
                            // Firmware rejected command without dropping USB transport.
                            if test_zone.is_some() {
                                *hw_bg.lock().unwrap() = Some((err, true));
                                maybe_repaint();
                            }
                        }
                        Err(err) => {
                            // Circuit breaker: halt HID writes on first transport failure until Reconnect.
                            controller = None;
                            stream_initialized = false;
                            ctrl_uses_stream = false;
                            halted = true;
                            refresh_awcc(true, &mut last_awcc_check, &mut cached_awcc);
                            *status_bg.lock().unwrap() = if !cached_awcc.is_empty() {
                                ConnectionStatus::AwccBlocked(format!(
                                    "Competing app blocking ({})",
                                    cached_awcc.join(", ")
                                ))
                            } else {
                                ConnectionStatus::SafeHalted(err.clone())
                            };
                            *hw_bg.lock().unwrap() = Some((
                                format!(
                                    "HID error — lighting halted safely ({err}). Click Reconnect to retry."
                                ),
                                true,
                            ));
                            maybe_repaint();
                        }
                    }
                }

                if test_zone.is_some() {
                    let (lock, cvar) = &*shared_bg;
                    let guard = lock.lock().unwrap();
                    let (mut guard, _) = cvar.wait_timeout(guard, TEST_FLASH_DURATION).unwrap();
                    guard.pending = PendingUpdate::FullConfig;
                } else if ctrl_uses_stream && !hw_only && !halted {
                    let remaining = STREAM_FRAME_MIN_INTERVAL.saturating_sub(frame_start.elapsed());
                    if !remaining.is_zero() {
                        let (lock, cvar) = &*shared_bg;
                        let guard = lock.lock().unwrap();
                        if !guard.suspended
                            && !guard.stop
                            && !guard.hardware_only_sync
                            && guard.pending == PendingUpdate::None
                            && guard.test_zone.is_none()
                            && guard.hw_action.is_none()
                        {
                            let _ = cvar.wait_timeout(guard, remaining).unwrap();
                        }
                    }
                }
            }
        });

        Self {
            shared,
            status,
            hw_notice,
            start_time,
            handle: Mutex::new(Some(handle)),
        }
    }

    fn shutdown(&self) {
        {
            let (lock, cvar) = &*self.shared;
            lock.lock().unwrap().stop = true;
            cvar.notify_one();
        }
        if let Some(h) = self.handle.lock().unwrap().take() {
            let _ = h.join();
        }
    }

    fn set_suspended(&self, suspended: bool) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.suspended = suspended;
        guard.force_reopen = true;
        if !suspended {
            guard.pending = PendingUpdate::FullConfig;
        }
        cvar.notify_one();
    }

    fn update_config(&self, cfg: &LightingConfig, kind: PendingUpdate) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.config = cfg.clone();
        guard.pending = match (guard.pending, kind) {
            (PendingUpdate::FullConfig, _) | (_, PendingUpdate::FullConfig) => {
                PendingUpdate::FullConfig
            }
            (PendingUpdate::DimOnly, _) | (_, PendingUpdate::DimOnly) => PendingUpdate::DimOnly,
            _ => PendingUpdate::None,
        };
        cvar.notify_one();
    }

    fn test_zone(&self, zone: u8) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.test_zone = Some(zone);
        cvar.notify_one();
    }

    fn trigger_hardware_action(&self, cfg: &LightingConfig, action: HardwareActionKind) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.config = cfg.clone();
        guard.hw_action = Some(action);
        cvar.notify_one();
    }

    fn reconnect(&self) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.force_reopen = true;
        guard.pending = PendingUpdate::FullConfig;
        cvar.notify_one();
    }

    fn set_hardware_only_sync(&self, enabled: bool) {
        let (lock, cvar) = &*self.shared;
        let mut guard = lock.lock().unwrap();
        guard.hardware_only_sync = enabled;
        guard.pending = PendingUpdate::FullConfig;
        cvar.notify_one();
    }

    fn status(&self) -> ConnectionStatus {
        self.status.lock().unwrap().clone()
    }
}

impl Drop for HidWorker {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl Drop for AuroraApp {
    fn drop(&mut self) {
        if let Ok(mut fw) = self.fan_worker.lock() {
            fw.shutdown_reset();
        }
        self.worker.shutdown();
        self.tray = None;
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum FanProfileAction {
    Create,
    Rename,
    ConfirmDelete,
}

struct AuroraApp {
    tab: PrimaryTab,
    studio_sub: StudioSub,
    fans_sub: FansSub,
    settings_sub: SettingsSub,
    search_query: String,
    hwnd: isize,
    app_theme: AppTheme,
    config: LightingConfig,
    last_on_mode: LightingMode,
    active_scene_name: Option<String>,
    detected_zone_count: Option<u8>,
    hide_unused_zones: bool,
    zones_confirmed: bool,
    presets_path: PathBuf,
    presets: PresetsFile,
    new_preset_name: String,
    editing_zone: Option<usize>,
    edit_name_buf: String,
    scanner_active_zone: Option<(u8, Instant)>,
    confirm_nvm_modal: Option<HardwareActionKind>,
    start_with_windows: bool,
    minimize_to_tray: bool,
    launch_minimized: bool,
    hardware_only_sync: bool,
    ui_scale: f32,
    awcc_service: AwccServiceStatus,
    last_window_title: String,
    initial_hide_frames: u8,
    hidden_to_tray: bool,
    allow_quit: bool,
    win_visible: Arc<AtomicBool>,
    notice: Option<(String, bool)>,
    worker: Arc<HidWorker>,
    fan_config: FanConfig,
    fan_worker: Arc<Mutex<FanWorker>>,
    selected_fan_idx: usize,
    selected_sensor_idx: usize,
    fan_profile_modal: Option<FanProfileAction>,
    fan_profile_input: String,
    dragging_curve_node: Option<usize>,
    show_advanced_info: bool,
    preview_angle: PreviewAngle,
    focused_preview_zone: Option<usize>,
    brand_icon: Option<egui::TextureHandle>,
    tray: Option<TrayController>,
}

impl AuroraApp {
    fn new(cc: &eframe::CreationContext<'_>, start_hidden: bool) -> Self {
        let presets_path = default_presets_path();
        let (mut presets, mut notice) = match PresetsFile::load_or_create(&presets_path) {
            Ok(p) => (p, None),
            Err(err) => (PresetsFile::starter(), Some((err, true))),
        };
        presets.fan.ensure_builtins();
        let app_theme = presets.app_theme;
        let minimize_to_tray = presets.minimize_to_tray;
        let launch_minimized = presets.launch_minimized;
        let should_hide_on_start = start_hidden || launch_minimized;
        let hardware_only_sync = presets.hardware_only_sync;
        let ui_scale = presets.ui_scale.clamp(0.85, 1.30);
        install_vodka_fonts(&cc.egui_ctx);
        configure_style(&cc.egui_ctx, app_theme);
        cc.egui_ctx.set_zoom_factor(ui_scale);

        let hwnd = extract_hwnd(cc);
        apply_glass_backdrop(hwnd, app_theme == AppTheme::TransparentGlass);

        let config = presets.current_config();
        let hide_unused_zones = presets.hide_unused_zones;
        let zones_confirmed = presets.zones_confirmed;
        let active_scene_name = presets
            .presets
            .iter()
            .find(|(_, entry)| {
                entry.to_config().ok().is_some_and(|c| {
                    c.mode == config.mode
                        && c.colors == config.colors
                        && c.gradient == config.gradient
                        && c.brightness == config.brightness
                        && c.speed == config.speed
                })
            })
            .map(|(name, _)| name.clone());
        let fan_config = presets.fan.clone();
        let last_on_mode = if config.mode == LightingMode::Off {
            LightingMode::Gradient
        } else {
            config.mode
        };
        let start_with_windows = is_startup_enabled();
        if presets.start_with_windows != start_with_windows {
            presets.start_with_windows = start_with_windows;
            let _ = presets.save(&presets_path);
        }

        let win_visible = Arc::new(AtomicBool::new(!should_hide_on_start));
        let worker = Arc::new(HidWorker::spawn(
            cc.egui_ctx.clone(),
            config.clone(),
            hardware_only_sync,
            Instant::now(),
            Arc::clone(&win_visible),
        ));
        let ctx_fan = cc.egui_ctx.clone();
        let win_visible_fan = Arc::clone(&win_visible);
        let fan_worker = Arc::new(Mutex::new(FanWorker::spawn(
            fan_config.clone(),
            Arc::new(move || {
                if win_visible_fan.load(Ordering::Relaxed) {
                    ctx_fan.request_repaint();
                }
            }),
        )));

        let worker_pwr = Arc::clone(&worker);
        let fan_pwr = Arc::clone(&fan_worker);
        let ctx_pwr = cc.egui_ctx.clone();
        install_power_monitor(
            hwnd,
            Arc::new(move |suspended| {
                worker_pwr.set_suspended(suspended);
                fan_pwr.lock().unwrap().set_suspended(suspended);
                ctx_pwr.request_repaint();
            }),
        );

        let worker_tray = Arc::clone(&worker);
        let fan_tray = Arc::clone(&fan_worker);
        let tray = match TrayController::init(
            cc.egui_ctx.clone(),
            hwnd,
            Arc::new(move |cfg| worker_tray.update_config(cfg, PendingUpdate::FullConfig)),
            Arc::new(move |fc| fan_tray.lock().unwrap().update_config(fc)),
        ) {
            Ok(t) => Some(t),
            Err(err) => {
                notice = Some((err, true));
                None
            }
        };
        let brand_icon = decode_png_rgba(APP_ICON_PNG).ok().map(|(rgba, w, h)| {
            let image = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
            cc.egui_ctx
                .load_texture("alienrgb_brand_icon", image, egui::TextureOptions::LINEAR)
        });
        let awcc_service = query_awcc_service();

        Self {
            tab: PrimaryTab::Studio,
            studio_sub: StudioSub::Lighting,
            fans_sub: FansSub::Curves,
            settings_sub: SettingsSub::Appearance,
            search_query: String::new(),
            hwnd,
            app_theme,
            config,
            last_on_mode,
            active_scene_name,
            detected_zone_count: None,
            hide_unused_zones,
            zones_confirmed,
            presets_path,
            presets,
            new_preset_name: String::new(),
            editing_zone: None,
            edit_name_buf: String::new(),
            scanner_active_zone: None,
            confirm_nvm_modal: None,
            start_with_windows,
            minimize_to_tray,
            launch_minimized,
            hardware_only_sync,
            ui_scale,
            awcc_service,
            last_window_title: String::new(),
            initial_hide_frames: if should_hide_on_start { 2 } else { 0 },
            hidden_to_tray: should_hide_on_start,
            allow_quit: false,
            win_visible,
            notice,
            worker,
            fan_config,
            fan_worker,
            selected_fan_idx: 0,
            selected_sensor_idx: 0,
            fan_profile_modal: None,
            fan_profile_input: String::new(),
            dragging_curve_node: None,
            show_advanced_info: false,
            preview_angle: PreviewAngle::Iso,
            focused_preview_zone: None,
            brand_icon,
            tray,
        }
    }

    fn controller_zone_limit(&self) -> usize {
        if let Some(c) = self.detected_zone_count {
            (c as usize).clamp(1, MAX_ZONES)
        } else {
            let highest_en = self
                .config
                .enabled
                .iter()
                .rposition(|&e| e)
                .map_or(2, |i| i + 1);
            highest_en.clamp(2, 4)
        }
    }

    fn active_zone_count(&self) -> usize {
        let limit = self.controller_zone_limit();
        (0..limit).filter(|&i| self.config.enabled[i]).count()
    }

    fn display_zone_count(&self) -> usize {
        let limit = self.controller_zone_limit();
        let active = self.active_zone_count();
        if self.hide_unused_zones || self.zones_confirmed {
            active.max(1)
        } else {
            limit
        }
    }

    fn sync_and_persist(&mut self, kind: PendingUpdate) {
        if self.config.mode != LightingMode::Off {
            self.last_on_mode = self.config.mode;
        }
        self.worker.update_config(&self.config, kind);
        self.presets.app_theme = self.app_theme;
        self.presets.hide_unused_zones = self.hide_unused_zones;
        self.presets.zones_confirmed = self.zones_confirmed;
        self.presets.set_state(&self.config);
        self.presets.start_with_windows = self.start_with_windows;
        self.presets.minimize_to_tray = self.minimize_to_tray;
        self.presets.launch_minimized = self.launch_minimized;
        self.presets.hardware_only_sync = self.hardware_only_sync;
        self.presets.ui_scale = self.ui_scale;
        if let Err(err) = self.presets.save(&self.presets_path) {
            self.notice = Some((err, true));
        }
    }

    fn sync_fan_and_persist(&mut self) {
        self.fan_worker
            .lock()
            .unwrap()
            .update_config(&self.fan_config);
        self.presets.fan = self.fan_config.clone();
        if let Err(err) = self.presets.save(&self.presets_path) {
            self.notice = Some((err, true));
        }
    }

    fn toggle_power(&mut self) {
        self.config.mode = if self.config.mode == LightingMode::Off {
            self.last_on_mode
        } else {
            LightingMode::Off
        };
        self.sync_and_persist(PendingUpdate::FullConfig);
    }

    fn apply_scene(&mut self, name: &str, scene_cfg: LightingConfig) {
        let mut next = scene_cfg;
        next.enabled = self.config.enabled;
        next.names = self.config.names.clone();
        next.hardware_only_sync = self.hardware_only_sync;
        self.config = next;
        self.active_scene_name = Some(name.to_string());
        self.notice = Some((format!("Applied scene '{name}'."), false));
        self.sync_and_persist(PendingUpdate::FullConfig);
    }

    fn reset_active_section(&mut self, ctx: &egui::Context) {
        match self.tab {
            PrimaryTab::Studio | PrimaryTab::Scenes => {
                if let Ok(cfg) = self.presets.get_preset("Cyberpunk") {
                    self.apply_scene("Cyberpunk", cfg);
                } else {
                    self.config = LightingConfig {
                        hardware_only_sync: self.hardware_only_sync,
                        ..LightingConfig::default()
                    };
                    self.sync_and_persist(PendingUpdate::FullConfig);
                }
                self.notice = Some((
                    "Reset RGB lighting to Cyberpunk defaults.".to_string(),
                    false,
                ));
            }
            PrimaryTab::Fans | PrimaryTab::System => {
                self.fan_config.ensure_builtins();
                let _ = self.fan_config.select_profile("Balanced");
                self.fan_config.active = true;
                if let Some(p) = self.fan_config.active_profile_mut() {
                    for f in &mut p.fans {
                        f.manual_override = None;
                    }
                }
                self.sync_fan_and_persist();
                self.notice = Some(("Reset Fan Control to Balanced defaults.".to_string(), false));
            }
            PrimaryTab::Settings => {
                self.app_theme = AppTheme::EmberDark;
                configure_style(ctx, self.app_theme);
                apply_glass_backdrop(self.hwnd, false);
                self.presets.app_theme = self.app_theme;
                let _ = self.presets.save(&self.presets_path);
                self.notice = Some(("Reset Appearance theme to Ember Dark.".to_string(), false));
            }
        }
    }
}

impl eframe::App for AuroraApp {
    fn clear_color(&self, _visuals: &egui::Visuals) -> [f32; 4] {
        let pal = self.app_theme.palette();
        if pal.is_transparent {
            [0.0, 0.0, 0.0, 0.0]
        } else {
            pal.bg.to_normalized_gamma_f32()
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut tray_show = false;
        let mut tray_quit = false;
        let mut tray_cfg = None;
        let mut tray_fan = None;
        if let Some(ref tray) = self.tray {
            tray_show = tray.show_requested.swap(false, Ordering::SeqCst);
            tray_quit = tray.quit_requested.load(Ordering::SeqCst);
            tray_cfg = tray.pending_config.lock().unwrap().take();
            tray_fan = tray.pending_fan.lock().unwrap().take();
        }

        if let Some((cfg, msg)) = tray_cfg {
            self.config = cfg;
            if self.config.mode != LightingMode::Off {
                self.last_on_mode = self.config.mode;
            }
            self.notice = Some((msg, false));
        }
        if let Some((profile_name, msg)) = tray_fan {
            let _ = self.fan_config.select_profile(&profile_name);
            self.fan_config.active = true;
            self.notice = Some((msg, false));
        }
        if tray_show && !tray_quit {
            self.hidden_to_tray = false;
            self.initial_hide_frames = 0;
            self.win_visible.store(true, Ordering::Relaxed);
            show_win32_window(self.hwnd);
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
            ui.ctx().request_repaint();
        }
        if tray_quit {
            self.allow_quit = true;
            self.hidden_to_tray = false;
            self.fan_worker.lock().unwrap().shutdown_reset();
            self.worker.shutdown();
            self.tray = None;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            return;
        }

        if ui.ctx().input(|i| i.viewport().close_requested()) {
            if !self.allow_quit && self.minimize_to_tray {
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Visible(false));
                hide_win32_window(self.hwnd);
                self.hidden_to_tray = true;
                self.win_visible.store(false, Ordering::Relaxed);
                ui.ctx().request_repaint_after(Duration::from_secs(5));
                return;
            }
            self.fan_worker.lock().unwrap().shutdown_reset();
            self.worker.shutdown();
            self.tray = None;
        }

        if let Some(hw_msg) = self.worker.hw_notice.lock().unwrap().take() {
            self.notice = Some(hw_msg);
        }
        if let Some((_, until)) = self.scanner_active_zone {
            let now = Instant::now();
            if now >= until {
                self.scanner_active_zone = None;
            } else {
                ui.ctx()
                    .request_repaint_after(until.saturating_duration_since(now));
            }
        }

        let pal = self.app_theme.palette();
        let elapsed = self.worker.start_time.elapsed().as_secs_f32();
        // Defeat eframe 0.38's unconditional `window.set_visible(true)` in post_rendering()
        // after Frame 0: stay off-screen on Frame 0, then hide cleanly into the tray on Frame 1.
        if self.initial_hide_frames > 0 {
            self.initial_hide_frames -= 1;
            if self.initial_hide_frames == 0 {
                self.hidden_to_tray = true;
                self.win_visible.store(false, Ordering::Relaxed);
                hide_win32_window(self.hwnd);
                ui.ctx()
                    .send_viewport_cmd(egui::ViewportCommand::Visible(false));
                ui.ctx().request_repaint_after(Duration::from_secs(5));
                return;
            }
            ui.ctx().request_repaint();
            return;
        }
        if self.hidden_to_tray && is_win32_window_visible(self.hwnd) {
            self.hidden_to_tray = false;
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Visible(true));
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Focus);
        }
        let window_visible = !self.hidden_to_tray && is_win32_window_visible(self.hwnd);
        self.win_visible.store(window_visible, Ordering::Relaxed);
        if !window_visible {
            ui.ctx().request_repaint_after(Duration::from_secs(5));
        } else if self.config.mode.is_visually_animated(&self.config.gradient) {
            ui.ctx().request_repaint_after(Duration::from_millis(33));
        }

        let live_colors = self.config.compute_frame_colors(elapsed, true);
        let conn = self.worker.status();
        if let ConnectionStatus::Connected { caps, .. } = &conn {
            self.detected_zone_count = Some(caps.max_zones);
        }
        let tel: FanTelemetry = self.fan_worker.lock().unwrap().telemetry();
        if window_visible && tel.calibrating {
            ui.ctx().request_repaint_after(Duration::from_millis(120));
        }
        let calib_res = self.fan_worker.lock().unwrap().take_calibration_result();
        if let Some(peaks) = calib_res {
            self.fan_config.calibrated_max_rpms = peaks.clone();
            self.sync_fan_and_persist();
            let summary: Vec<String> = peaks
                .iter()
                .enumerate()
                .map(|(i, rpm)| format!("{} {} RPM", clean_fan_title(i, &format!("Fan {i}")), rpm))
                .collect();
            self.notice = Some((
                format!("Fan calibration complete: {}", summary.join(", ")),
                false,
            ));
        }

        let conn_verified = conn.connected_caps().is_some_and(|c| c.is_verified());
        let badge_title = if matches!(conn, ConnectionStatus::SafeHalted(_)) {
            "Halted"
        } else if conn.connected_caps().is_some() && !conn_verified {
            "Experimental"
        } else {
            tel.system_identity.status_badge
        };
        let desired_title = format!(
            "AlienRGB Rust v{} — {} [{}]",
            env!("CARGO_PKG_VERSION"),
            tel.system_identity.model,
            badge_title
        );
        if self.last_window_title != desired_title {
            self.last_window_title = desired_title.clone();
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::Title(desired_title));
        }

        if !window_visible {
            return;
        }

        // 1. TOP PRIMARY NAV + SUB-NAV BAR
        self.render_top_bar(ui, pal);

        // 2. STICKY BOTTOM ACTION BAR
        self.render_bottom_bar(ui, pal, &conn, &tel);

        // 3. RIGHT STICKY INSPECTOR PANEL
        self.render_right_inspector(ui, pal, live_colors, &tel);

        // 4. LEFT MAIN COLUMN (~69% width) WITH VISIBLE VERTICAL SCROLLBAR
        let main_scroll_id = if self.tab == PrimaryTab::Fans && self.fans_sub == FansSub::Curves {
            "fans_curves_scroll"
        } else {
            "v7_main_scroll"
        };
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(pal.bg)
                    .inner_margin(egui::Margin::symmetric(16, 12)),
            )
            .show(ui, |ui| {
                if !pal.is_light && !pal.is_transparent {
                    paint_ambient_canvas_glow(ui.painter(), ui.max_rect(), pal);
                }
                egui::ScrollArea::vertical()
                    .id_salt(main_scroll_id)
                    .auto_shrink([false, false])
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
                    .show(ui, |ui| {
                        ui.set_width((ui.available_width() - 10.0).max(240.0));
                        let query = self.search_query.trim().to_ascii_lowercase();
                        if !query.is_empty() {
                            self.render_search_results(ui, pal, &query, &tel);
                        } else {
                            match self.tab {
                                PrimaryTab::Studio => self.ui_studio(ui, pal, elapsed),
                                PrimaryTab::Scenes => self.ui_scenes(ui, pal),
                                PrimaryTab::Fans => self.ui_fans(ui, pal, &tel),
                                PrimaryTab::System => self.ui_system(ui, pal, &conn, &tel),
                                PrimaryTab::Settings => self.ui_settings(ui, pal, &conn, &tel),
                            }
                        }
                    });
            });

        // 5. CENTERED HARDWARE CONFIRMATION MODAL (ALWAYS VISIBLE)
        if let Some(pending) = self.confirm_nvm_modal {
            let msg = match pending {
                HardwareActionKind::SaveNvm => {
                    "Save current lighting to your PC so it stays active when the app is closed?"
                }
                HardwareActionKind::ResetNvm => {
                    "Restore default Alienware Blue lighting in PC memory (0x0061 + safe 0x005C)?"
                }
                HardwareActionKind::FixPowerSlot => "",
            };
            egui::Window::new("Confirm Hardware Action")
                .collapsible(false)
                .resizable(false)
                .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
                .frame(
                    egui::Frame::new()
                        .fill(pal.card)
                        .stroke(Stroke::new(1.5, pal.accent))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(16.0),
                )
                .show(ui.ctx(), |ui| {
                    ui.set_max_width(360.0);
                    ui.label(egui::RichText::new(msg).size(12.5).color(WARN_AMBER));
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        if bracket_btn(ui, pal, "CONFIRM", true).clicked() {
                            self.confirm_nvm_modal = None;
                            if pending == HardwareActionKind::ResetNvm {
                                let enabled = self.config.enabled;
                                let names = self.config.names.clone();
                                let hw_only = self.hardware_only_sync;
                                self.config = LightingConfig::default();
                                self.config.enabled = enabled;
                                self.config.names = names;
                                self.config.hardware_only_sync = hw_only;
                                self.active_scene_name = None;
                                self.presets.set_state(&self.config);
                                let _ = self.presets.save(&self.presets_path);
                            }
                            self.worker.trigger_hardware_action(&self.config, pending);
                        }
                        if bracket_btn(ui, pal, "CANCEL", false).clicked() {
                            self.confirm_nvm_modal = None;
                        }
                    });
                });
        }
    }
}

impl AuroraApp {
    fn render_top_bar(&mut self, ui: &mut egui::Ui, pal: ThemePalette) {
        let has_sub = matches!(
            self.tab,
            PrimaryTab::Studio | PrimaryTab::Fans | PrimaryTab::Settings
        );
        let bar_h = if has_sub { 88.0 } else { 54.0 };

        egui::Panel::top("v7_top_nav")
            .exact_size(bar_h)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.rail)
                    .stroke(Stroke::new(1.0, pal.border))
                    .inner_margin(egui::Margin::symmetric(16, 10)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    draw_brand_mark(ui, pal, self.brand_icon.as_ref());
                    ui.add_space(16.0);

                    let tab_font = display_font(12.5);
                    let mut tab_widths = Vec::with_capacity(PrimaryTab::ALL.len());
                    let mut total_tabs_w = 0.0f32;
                    for (idx, (_, label)) in PrimaryTab::ALL.iter().enumerate() {
                        let tw = ui
                            .painter()
                            .layout_no_wrap(label.to_string(), tab_font.clone(), pal.text_primary)
                            .size()
                            .x;
                        let pw = (tw + 28.0).ceil().max(68.0);
                        tab_widths.push(pw);
                        if idx > 0 {
                            total_tabs_w += 4.0;
                        }
                        total_tabs_w += pw;
                    }
                    let (strip_rect, _) =
                        ui.allocate_exact_size(Vec2::new(total_tabs_w, 30.0), egui::Sense::hover());
                    let active_idx = PrimaryTab::ALL
                        .iter()
                        .position(|(t, _)| *t == self.tab)
                        .unwrap_or(0);
                    let mut tab_rects = Vec::with_capacity(PrimaryTab::ALL.len());
                    let mut cur_x = strip_rect.left();
                    for pw in &tab_widths {
                        tab_rects.push(Rect::from_min_size(
                            Pos2::new(cur_x, strip_rect.top()),
                            Vec2::new(*pw, 30.0),
                        ));
                        cur_x += *pw + 4.0;
                    }
                    let target_rect = tab_rects[active_idx];
                    let slab_x = ui.ctx().animate_value_with_time(
                        ui.scope_id().with("top_slab_x"),
                        target_rect.left(),
                        0.24,
                    );
                    let slab_w = ui.ctx().animate_value_with_time(
                        ui.scope_id().with("top_slab_w"),
                        target_rect.width(),
                        0.24,
                    );
                    let slab_rect = Rect::from_min_size(
                        Pos2::new(slab_x, strip_rect.top()),
                        Vec2::new(slab_w, 30.0),
                    );
                    let sp = ui.painter_at(strip_rect.expand(8.0));
                    let tab_radius = CornerRadius::same(15);
                    paint_slab_pill(&sp, slab_rect, tab_radius, pal, 0.0);

                    for (idx, &(t, label)) in PrimaryTab::ALL.iter().enumerate() {
                        let rect = tab_rects[idx];
                        let resp = ui.interact(
                            rect,
                            ui.scope_id().with(("top_tab_btn", label)),
                            egui::Sense::click(),
                        );
                        let active = self.tab == t;
                        let anim = ui.ctx().animate_bool_with_time_and_easing(
                            ui.scope_id().with(("top_tab_act", label)),
                            active,
                            ANIM_SPEED,
                            easing::cubic_out,
                        );
                        let hov = ui.ctx().animate_bool_with_time_and_easing(
                            ui.scope_id().with(("top_tab_hov", label)),
                            resp.hovered(),
                            0.14,
                            easing::cubic_out,
                        );
                        if !active && hov > 0.02 {
                            sp.rect_filled(
                                rect,
                                tab_radius,
                                to_color32_raw(pal.surface_hover, (210.0 * hov) as u8),
                            );
                            sp.rect_stroke(
                                rect,
                                tab_radius,
                                Stroke::new(
                                    1.0,
                                    to_color32_raw(pal.border_hover, (180.0 * hov) as u8),
                                ),
                                StrokeKind::Inside,
                            );
                        }
                        let text_col = pal
                            .text_muted
                            .lerp_to_gamma(pal.text_primary, hov)
                            .lerp_to_gamma(pal.accent_fg, anim);
                        sp.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            label,
                            tab_font.clone(),
                            text_col,
                        );
                        if resp.clicked() {
                            self.tab = t;
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let active_fan = self.fan_config.active_profile.clone();
                        egui::ComboBox::from_id_salt("v7_profile_dropdown")
                            .width(104.0)
                            .selected_text(
                                egui::RichText::new(&active_fan)
                                    .size(11.5)
                                    .strong()
                                    .color(pal.accent),
                            )
                            .show_ui(ui, |ui| {
                                ui.label(
                                    egui::RichText::new("Fan Profiles")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.text_muted),
                                );
                                let names: Vec<String> = self
                                    .fan_config
                                    .profiles
                                    .iter()
                                    .map(|p| p.name.clone())
                                    .collect();
                                for name in names {
                                    let sel = self.fan_config.active_profile == name;
                                    if ui.selectable_label(sel, &name).clicked() {
                                        let _ = self.fan_config.select_profile(&name);
                                        self.sync_fan_and_persist();
                                    }
                                }
                                ui.separator();
                                ui.label(
                                    egui::RichText::new("RGB Scenes")
                                        .size(10.0)
                                        .strong()
                                        .color(pal.text_muted),
                                );
                                let scene_names: Vec<String> =
                                    self.presets.presets.keys().cloned().collect();
                                for sname in scene_names {
                                    let sel =
                                        self.active_scene_name.as_deref() == Some(sname.as_str());
                                    if ui.selectable_label(sel, &sname).clicked()
                                        && let Ok(cfg) = self.presets.get_preset(&sname)
                                    {
                                        self.apply_scene(&sname, cfg);
                                    }
                                }
                            });

                        if !self.search_query.is_empty() && ui.small_button("x").clicked() {
                            self.search_query.clear();
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.search_query)
                                .hint_text("Find a setting...")
                                .desired_width(136.0),
                        );
                    });
                });

                if has_sub {
                    ui.add_space(6.0);
                    match self.tab {
                        PrimaryTab::Studio => {
                            let labels: Vec<&str> =
                                StudioSub::ALL.iter().map(|(_, l)| *l).collect();
                            let active_i = StudioSub::ALL
                                .iter()
                                .position(|(s, _)| *s == self.studio_sub)
                                .unwrap_or(0);
                            if let Some(next_i) =
                                draw_sub_tab_bar(ui, pal, "studio_sub", &labels, active_i)
                            {
                                self.studio_sub = StudioSub::ALL[next_i].0;
                            }
                        }
                        PrimaryTab::Fans => {
                            let labels: Vec<&str> = FansSub::ALL.iter().map(|(_, l)| *l).collect();
                            let active_i = FansSub::ALL
                                .iter()
                                .position(|(s, _)| *s == self.fans_sub)
                                .unwrap_or(0);
                            if let Some(next_i) =
                                draw_sub_tab_bar(ui, pal, "fans_sub", &labels, active_i)
                            {
                                self.fans_sub = FansSub::ALL[next_i].0;
                            }
                        }
                        PrimaryTab::Settings => {
                            let labels: Vec<&str> =
                                SettingsSub::ALL.iter().map(|(_, l)| *l).collect();
                            let active_i = SettingsSub::ALL
                                .iter()
                                .position(|(s, _)| *s == self.settings_sub)
                                .unwrap_or(0);
                            if let Some(next_i) =
                                draw_sub_tab_bar(ui, pal, "settings_sub", &labels, active_i)
                            {
                                self.settings_sub = SettingsSub::ALL[next_i].0;
                            }
                        }
                        _ => {}
                    }
                }
            });
    }

    fn render_bottom_bar(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        conn: &ConnectionStatus,
        tel: &FanTelemetry,
    ) {
        egui::Panel::bottom("v7_bottom_bar")
            .exact_size(46.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.rail)
                    .stroke(Stroke::new(1.0, pal.border))
                    .inner_margin(egui::Margin::symmetric(16, 8)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let (dot_col, status_label) = match &conn {
                        ConnectionStatus::Connected {
                            caps,
                            elc: Some(elc),
                            ..
                        } => (
                            STATUS_GREEN,
                            format!(
                                "{} • Connected • Platform 0x{:04X}",
                                caps.api_version.code(),
                                elc.platform_id
                            ),
                        ),
                        ConnectionStatus::Connected {
                            caps, elc: None, ..
                        } => (
                            STATUS_GREEN,
                            format!(
                                "{} • Connected • {}",
                                caps.api_version.code(),
                                caps.device_profile
                            ),
                        ),
                        ConnectionStatus::Connecting => (pal.accent, "Connecting".to_string()),
                        ConnectionStatus::AwccBlocked(_) => {
                            (STATUS_RED, "AWCC Blocking".to_string())
                        }
                        ConnectionStatus::SafeHalted(_) => {
                            (STATUS_RED, "Halted Safely (HID Error)".to_string())
                        }
                        ConnectionStatus::Disconnected(_) => {
                            (STATUS_RED, "Disconnected".to_string())
                        }
                    };
                    let zcount = self.display_zone_count();
                    let gpu_str = tel
                        .sensors
                        .iter()
                        .find(|s| s.sensor_id == SENSOR_ID_NVIDIA_GPU)
                        .map(|s| format!(" • GPU {}°C", s.temp_c))
                        .unwrap_or_default();
                    let fan_str = if tel.calibrating {
                        " • Fan: Calibrating...".to_string()
                    } else if self.fan_config.active {
                        format!(" • Fan: {}", self.fan_config.active_profile)
                    } else {
                        " • Fan: Auto".to_string()
                    };

                    egui::Frame::new()
                        .fill(pal.accent_bg)
                        .stroke(Stroke::new(1.0, pal.accent))
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(7, 2))
                        .show(ui, |ui| {
                            ui.label(
                                egui::RichText::new(concat!("v", env!("CARGO_PKG_VERSION")))
                                    .size(10.5)
                                    .strong()
                                    .color(pal.accent),
                            );
                        });
                    ui.add_space(4.0);
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(9.0), egui::Sense::hover());
                    ui.painter().circle_filled(r.center(), 4.0, dot_col);
                    let status_w = (ui.available_width() - 150.0).max(120.0);
                    ui.allocate_ui(Vec2::new(status_w, 20.0), |ui| {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(format!(
                                    "{status_label} • {zcount} Zones{gpu_str}{fan_str}"
                                ))
                                .size(11.0)
                                .color(pal.text_muted),
                            )
                            .truncate(),
                        );
                    });
                    if matches!(
                        conn,
                        ConnectionStatus::SafeHalted(_) | ConnectionStatus::Disconnected(_)
                    ) {
                        ui.add_space(6.0);
                        if bracket_btn(ui, pal, "RECONNECT", true).clicked() {
                            self.worker.reconnect();
                        }
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let is_on = self.config.mode != LightingMode::Off;
                        let pwr_id = ui.scope_id().with("bottom_power_pill");
                        let (pwr_rect, pwr_resp) =
                            ui.allocate_exact_size(Vec2::new(124.0, 29.0), egui::Sense::click());
                        let on_t = ui.ctx().animate_bool_with_time_and_easing(
                            pwr_id.with("on"),
                            is_on,
                            ANIM_SPEED,
                            easing::cubic_out,
                        );
                        let hov_t = ui.ctx().animate_bool_with_time_and_easing(
                            pwr_id.with("hov"),
                            pwr_resp.hovered(),
                            0.14,
                            easing::cubic_out,
                        );
                        let off_fill = pal.surface.lerp_to_gamma(pal.surface_hover, hov_t);
                        let stroke_col = pal
                            .border
                            .lerp_to_gamma(pal.border_hover, hov_t)
                            .lerp_to_gamma(pal.accent, on_t);
                        let text_col = pal
                            .text_muted
                            .lerp_to_gamma(pal.text_primary, hov_t)
                            .lerp_to_gamma(pal.accent_fg, on_t);
                        let p = ui.painter_at(pwr_rect.expand(8.0));
                        let pwr_rad = CornerRadius::same(14);
                        if on_t > 0.02 {
                            p.rect_filled(pwr_rect, pwr_rad, off_fill);
                            if on_t > 0.98 {
                                paint_slab_pill(&p, pwr_rect, pwr_rad, pal, hov_t);
                            } else {
                                p.rect_filled(
                                    pwr_rect,
                                    pwr_rad,
                                    off_fill.lerp_to_gamma(pal.accent, on_t),
                                );
                                p.rect_stroke(
                                    pwr_rect,
                                    pwr_rad,
                                    Stroke::new(1.0, stroke_col),
                                    StrokeKind::Inside,
                                );
                            }
                        } else {
                            p.rect_filled(pwr_rect, pwr_rad, off_fill);
                            p.rect_stroke(
                                pwr_rect,
                                pwr_rad,
                                Stroke::new(1.0, stroke_col),
                                StrokeKind::Inside,
                            );
                        }
                        let ic = Pos2::new(pwr_rect.left() + 19.0, pwr_rect.center().y);
                        if is_on {
                            p.add(egui::Shape::convex_polygon(
                                vec![
                                    Pos2::new(ic.x - 3.5, ic.y - 4.5),
                                    Pos2::new(ic.x + 4.5, ic.y),
                                    Pos2::new(ic.x - 3.5, ic.y + 4.5),
                                ],
                                text_col,
                                Stroke::NONE,
                            ));
                        } else {
                            p.rect_filled(
                                Rect::from_center_size(ic, Vec2::splat(7.5)),
                                CornerRadius::same(1),
                                text_col,
                            );
                        }
                        p.text(
                            Pos2::new(pwr_rect.center().x + 6.0, pwr_rect.center().y),
                            egui::Align2::CENTER_CENTER,
                            if is_on { "POWER ON" } else { "POWER OFF" },
                            display_font(12.0),
                            text_col,
                        );
                        if pwr_resp.clicked() {
                            self.toggle_power();
                        }

                        if let Some((msg, is_err)) = &self.notice {
                            ui.add_space(10.0);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(msg).size(11.0).color(if *is_err {
                                        STATUS_RED
                                    } else {
                                        pal.text_dim
                                    }),
                                )
                                .truncate(),
                            );
                        }
                    });
                });
            });
    }

    fn render_right_inspector(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        live_colors: [RgbColor; MAX_ZONES],
        tel: &FanTelemetry,
    ) {
        egui::Panel::right("v7_inspector")
            .exact_size(364.0)
            .resizable(false)
            .frame(
                egui::Frame::new()
                    .fill(pal.rail)
                    .stroke(Stroke::new(1.0, pal.border))
                    .inner_margin(egui::Margin {
                        left: 12,
                        right: 12,
                        top: 10,
                        bottom: 12,
                    }),
            )
            .show(ui, |ui| {
                // Top: Futuristic 3D Wireframe Hologram LIVE PREVIEW Card
                let prev_frame = egui::Frame::new()
                    .fill(pal.card)
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("LIVE PREVIEW")
                                    .size(10.0)
                                    .strong()
                                    .color(pal.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    ui.label(
                                        egui::RichText::new("3D CHASSIS HOLOGRAM")
                                            .size(9.5)
                                            .monospace()
                                            .color(pal.text_dim),
                                    );
                                },
                            );
                        });
                        ui.add_space(5.0);

                        draw_chassis_hologram(
                            ui,
                            HologramProps {
                                angle: self.preview_angle,
                                colors: live_colors,
                                enabled: self.config.enabled,
                                zone_limit: self.display_zone_count(),
                                panel_bg: pal.rail,
                                border_col: pal.border,
                                text_primary: pal.text_primary,
                                text_muted: pal.text_muted,
                                accent: pal.accent,
                                focused_zone: &mut self.focused_preview_zone,
                            },
                            218.0,
                        );
                        ui.add_space(6.0);

                        // Centered 4 camera angle pills below hologram
                        let angle_labels: Vec<&str> =
                            PreviewAngle::ALL.iter().map(|(_, l)| *l).collect();
                        let mut a_idx = PreviewAngle::ALL
                            .iter()
                            .position(|(a, _)| *a == self.preview_angle)
                            .unwrap_or(0);
                        ui.horizontal(|ui| {
                            let strip_w = 248.0;
                            let pad = ((ui.available_width() - strip_w) * 0.5).max(0.0);
                            ui.add_space(pad);
                            ui.allocate_ui(Vec2::new(strip_w, 26.0), |ui| {
                                if preview_pill_strip(
                                    ui,
                                    pal,
                                    "prev_angle",
                                    &angle_labels,
                                    &mut a_idx,
                                    10.0,
                                ) {
                                    self.preview_angle = PreviewAngle::ALL[a_idx].0;
                                }
                            });
                        });
                    });
                paint_corner_brackets(
                    &ui.painter_at(prev_frame.response.rect.expand(2.0)),
                    prev_frame.response.rect,
                    8.0,
                    to_color32_raw(pal.accent, 190),
                );

                ui.add_space(6.0);

                // Bottom: Full-Width HARDWARE TELEMETRY Card + Full-Width [ RESET SECTION ]
                let tel_frame = egui::Frame::new()
                    .fill(pal.bg.lerp_to_gamma(pal.card, 0.55))
                    .stroke(Stroke::new(1.0, pal.border))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(8.0)
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("HARDWARE TELEMETRY")
                                    .size(9.5)
                                    .strong()
                                    .color(pal.text_muted),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    let optimal = tel.sensors.iter().all(|s| s.temp_c < 85);
                                    ui.label(
                                        egui::RichText::new(if optimal {
                                            "SYS_STATUS // OPTIMAL"
                                        } else {
                                            "SYS_STATUS // WARM"
                                        })
                                        .size(9.5)
                                        .monospace()
                                        .strong()
                                        .color(if optimal { STATUS_GREEN } else { WARN_AMBER }),
                                    );
                                },
                            );
                        });
                        ui.add_space(5.0);

                        let cpu_t = tel
                            .sensors
                            .iter()
                            .find(|s| s.sensor_id == 257)
                            .map(|s| s.temp_c);
                        let gpu_s = tel
                            .sensors
                            .iter()
                            .find(|s| s.sensor_id == SENSOR_ID_NVIDIA_GPU)
                            .or_else(|| tel.sensors.iter().find(|s| s.sensor_id == 262));
                        let f0 = tel.fans.first();
                        let f1 = tel.fans.get(1);

                        let fan_pct =
                            |f: Option<&crate::fan::FanReading>| -> (String, f32, String) {
                                match f {
                                    Some(fan) => {
                                        let frac = if fan.max_rpm > 0 {
                                            fan.rpm as f32 / fan.max_rpm as f32
                                        } else {
                                            fan.target_boost as f32 / 100.0
                                        };
                                        let pct = (frac * 100.0).round().clamp(0.0, 100.0) as u32;
                                        (
                                            format!("{} RPM", fan.rpm),
                                            frac.clamp(0.0, 1.0),
                                            format!("{pct}%"),
                                        )
                                    }
                                    None => ("—".to_string(), 0.0, "0%".to_string()),
                                }
                            };

                        let (f0_val, f0_frac, f0_tag) = fan_pct(f0);
                        let (f1_val, f1_frac, f1_tag) = fan_pct(f1);

                        ui.columns(2, |cols| {
                            draw_telemetry_tile(
                                &mut cols[0],
                                pal,
                                "CPU",
                                cpu_t
                                    .map(|t| format!("{t}°C"))
                                    .unwrap_or_else(|| "—°C".to_string()),
                                cpu_t
                                    .map(|t| format!("{}%", t.clamp(0, 100)))
                                    .unwrap_or_else(|| "0%".to_string()),
                                cpu_t.map(|t| t as f32 / 100.0).unwrap_or(0.0),
                                temp_color(cpu_t.unwrap_or(40), pal.accent),
                            );
                            draw_telemetry_tile(
                                &mut cols[1],
                                pal,
                                "GPU • RTX 3080",
                                gpu_s
                                    .map(|s| format!("{}°C", s.temp_c))
                                    .unwrap_or_else(|| "—°C".to_string()),
                                gpu_s
                                    .map(|s| format!("{}%", s.temp_c.clamp(0, 100)))
                                    .unwrap_or_else(|| "0%".to_string()),
                                gpu_s.map(|s| s.temp_c as f32 / 100.0).unwrap_or(0.0),
                                temp_color(gpu_s.map(|s| s.temp_c).unwrap_or(40), pal.accent),
                            );
                        });
                        ui.add_space(5.0);
                        ui.columns(2, |cols| {
                            draw_telemetry_tile(
                                &mut cols[0],
                                pal,
                                "TOP FAN",
                                f0_val,
                                f0_tag,
                                f0_frac,
                                pal.accent,
                            );
                            draw_telemetry_tile(
                                &mut cols[1],
                                pal,
                                "FRONT FAN",
                                f1_val,
                                f1_tag,
                                f1_frac,
                                pal.accent,
                            );
                        });
                    });
                paint_corner_brackets(
                    &ui.painter_at(tel_frame.response.rect.expand(2.0)),
                    tel_frame.response.rect,
                    7.0,
                    to_color32_raw(pal.accent, 175),
                );

                ui.add_space(7.0);
                let rst_id = ui.scope_id().with("reset_section_btn");
                let (rst_rect, rst_resp) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 30.0),
                    egui::Sense::click(),
                );
                let rst_hov = ui.ctx().animate_bool_with_time_and_easing(
                    rst_id,
                    rst_resp.hovered(),
                    0.15,
                    easing::cubic_out,
                );
                let rp = ui.painter_at(rst_rect.expand(2.0));
                rp.rect_filled(
                    rst_rect,
                    CornerRadius::same(7),
                    pal.surface.lerp_to_gamma(pal.surface_hover, rst_hov),
                );
                rp.rect_stroke(
                    rst_rect,
                    CornerRadius::same(7),
                    Stroke::new(1.0, pal.border.lerp_to_gamma(pal.accent, rst_hov)),
                    StrokeKind::Inside,
                );
                paint_corner_brackets(
                    &rp,
                    rst_rect,
                    6.0,
                    pal.border_hover.lerp_to_gamma(pal.accent, rst_hov),
                );
                rp.text(
                    rst_rect.center(),
                    egui::Align2::CENTER_CENTER,
                    "[ RESET SECTION ]",
                    egui::FontId::monospace(11.5),
                    pal.text_muted.lerp_to_gamma(pal.accent, rst_hov),
                );
                if rst_resp.clicked() {
                    self.reset_active_section(ui.ctx());
                }
                ui.add_space(8.0);
            });
    }

    fn render_search_results(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        q: &str,
        tel: &FanTelemetry,
    ) {
        draw_micro_header(
            ui,
            pal,
            &format!(
                "SEARCH RESULTS // \"{}\"",
                self.search_query.trim().to_ascii_uppercase()
            ),
            "FILTERED",
        );

        let mut any = false;

        if "brightness dim lighting".contains(q) {
            any = true;
            let mut bright = self.config.brightness;
            let mut changed = false;
            setting_row(ui, pal, "sr_bright", "Brightness", "", |ui| {
                changed = minimal_slider(ui, pal, "sr_bright_s", &mut bright, 0..=100, "%");
            });
            if changed {
                self.config.brightness = bright;
                self.sync_and_persist(PendingUpdate::DimOnly);
            }
        }

        if "speed animation flow rainbow wave pulse".contains(q) {
            any = true;
            let mut speed = self.config.speed;
            let mut changed = false;
            setting_row(ui, pal, "sr_speed", "Speed", "", |ui| {
                changed = arrow_stepper(ui, pal, &mut speed, 10, 100, 5, "% SPD");
            });
            if changed {
                self.config.speed = speed;
                self.sync_and_persist(PendingUpdate::FullConfig);
            }
        }

        if "link all zones sync".contains(q) {
            any = true;
            let mut linked = self.config.link_zones;
            let mut changed = false;
            setting_row(
                ui,
                pal,
                "sr_link",
                "Link All Zones",
                "Sync every zone to one color.",
                |ui| {
                    changed = toggle_with_status(ui, "sr_link_tog", pal, &mut linked).changed();
                },
            );
            if changed {
                self.config.link_zones = linked;
                self.sync_and_persist(PendingUpdate::FullConfig);
            }
        }

        if "fan curve active smoothing hysteresis delay gpu".contains(q) {
            any = true;
            let mut fan_on = self.fan_config.active;
            let mut changed = false;
            setting_row(
                ui,
                pal,
                "sr_fan_active",
                "Custom Fan Curve",
                "Turn off for automatic fan control.",
                |ui| {
                    changed = toggle_with_status(ui, "sr_fan_tog", pal, &mut fan_on).changed();
                },
            );
            if changed {
                self.fan_config.active = fan_on;
                if !fan_on {
                    self.fan_worker.lock().unwrap().reset_to_bios_auto();
                }
                self.sync_fan_and_persist();
            }

            if let Some(prof) = self.fan_config.active_profile_mut() {
                let mut hyst = prof.hysteresis_c;
                let mut h_changed = false;
                setting_row(
                    ui,
                    pal,
                    "sr_hyst",
                    "Smoothing",
                    "Prevents rapid fan speed swings.",
                    |ui| {
                        h_changed = arrow_stepper(ui, pal, &mut hyst, 0, 10, 1, " °C");
                    },
                );
                if h_changed {
                    prof.hysteresis_c = hyst;
                    self.sync_fan_and_persist();
                }
            }
        }

        if "startup windows tray minimize launched minimized theme appearance scale awcc save flicker reset calibrate zone scanner gradient".contains(q) {
            if "startup windows launch tray".contains(q) {
                any = true;
                let mut start = self.start_with_windows;
                let mut changed = false;
                setting_row(
                    ui,
                    pal,
                    "sr_startup",
                    "Launch at Startup",
                    "Start minimized in the system tray.",
                    |ui| {
                        changed = toggle_with_status(ui, "sr_start_tog", pal, &mut start).changed();
                    },
                );
                if changed {
                    if let Err(err) = set_startup_enabled(start) {
                        self.notice = Some((err, true));
                    } else {
                        self.start_with_windows = start;
                        self.presets.start_with_windows = start;
                        let _ = self.presets.save(&self.presets_path);
                    }
                }
            }
            if "minimize tray close".contains(q) {
                any = true;
                let mut min_tray = self.minimize_to_tray;
                setting_row(
                    ui,
                    pal,
                    "sr_min_tray",
                    "Minimize to System Tray on Close",
                    "When ON, clicking X hides to the system tray. Use tray icon -> Quit to exit completely.",
                    |ui| {
                        if toggle_with_status(ui, "sr_mintray_tog", pal, &mut min_tray).changed() {
                            self.minimize_to_tray = min_tray;
                            self.presets.minimize_to_tray = min_tray;
                            let _ = self.presets.save(&self.presets_path);
                        }
                    },
                );
            }
            if "zone scanner unused".contains(q) {
                any = true;
                setting_row(
                    ui,
                    pal,
                    "sr_zones_jump",
                    "Zones & Scanner",
                    "Test physical LEDs, rename zones, or hide unused channels.",
                    |ui| {
                        if bracket_btn(ui, pal, "OPEN ZONES", true).clicked() {
                            self.tab = PrimaryTab::Studio;
                            self.studio_sub = StudioSub::Zones;
                            self.search_query.clear();
                        }
                    },
                );
            }
            if "theme appearance scale".contains(q) {
                any = true;
                setting_row(
                    ui,
                    pal,
                    "sr_app_jump",
                    "Appearance & UI Scale",
                    "Switch between Ember Dark, Obsidian Neon, Transparent Glass, Light, Crimson Core.",
                    |ui| {
                        if bracket_btn(ui, pal, "OPEN APPEARANCE", true).clicked() {
                            self.tab = PrimaryTab::Settings;
                            self.settings_sub = SettingsSub::Appearance;
                            self.search_query.clear();
                        }
                    },
                );
            }
            if "awcc save flicker reset calibrate hardware".contains(q) {
                any = true;
                setting_row(
                    ui,
                    pal,
                    "sr_hw_jump",
                    "Hardware Memory & Safety",
                    "Save to PC, Fix Flickering, Reset Lighting, or Calibrate Fans.",
                    |ui| {
                        if bracket_btn(ui, pal, "OPEN HARDWARE", true).clicked() {
                            self.tab = PrimaryTab::Settings;
                            self.settings_sub = SettingsSub::Hardware;
                            self.search_query.clear();
                        }
                    },
                );
            }
            if "gradient stops flow".contains(q) {
                any = true;
                setting_row(
                    ui,
                    pal,
                    "sr_grad_jump",
                    "Gradient Controls",
                    "Customize 2-4 color stops, direction, and spatial/flowing mode.",
                    |ui| {
                        if bracket_btn(ui, pal, "OPEN GRADIENT", true).clicked() {
                            self.tab = PrimaryTab::Studio;
                            self.studio_sub = StudioSub::Gradient;
                            self.search_query.clear();
                        }
                    },
                );
            }
        }

        if !any {
            let gpu_hint = tel
                .sensors
                .iter()
                .find(|s| s.sensor_id == SENSOR_ID_NVIDIA_GPU)
                .map(|s| format!(" (GPU: {}°C)", s.temp_c))
                .unwrap_or_default();
            ui.label(
                egui::RichText::new(format!(
                    "No settings matched \"{q}\". Try 'brightness', 'gradient', 'fan', 'smoothing', or 'startup'.{gpu_hint}"
                ))
                .size(12.0)
                .color(pal.text_dim),
            );
        }
    }

    fn ui_studio(&mut self, ui: &mut egui::Ui, pal: ThemePalette, elapsed: f32) {
        ui.add_space(4.0);

        let quick_names = ["Cyberpunk", "Northern Lights", "Solar Flare", "Vaporwave"];
        let mut is_preset_match = false;
        let mut items: Vec<(&str, &str, bool)> = quick_names
            .iter()
            .map(|&n| {
                let active = self.active_scene_name.as_deref() == Some(n);
                if active {
                    is_preset_match = true;
                }
                (n, "Scene", active)
            })
            .collect();
        items.push(("Custom", "Active Mix", !is_preset_match));

        if let Some(clicked_idx) = segmented_preset_strip(ui, pal, "studio_strip", &items) {
            if clicked_idx < quick_names.len() {
                let name = quick_names[clicked_idx];
                if let Ok(cfg) = self.presets.get_preset(name) {
                    self.apply_scene(name, cfg);
                }
            } else {
                self.active_scene_name = None;
                if self.config.mode == LightingMode::Off {
                    self.config.mode = self.last_on_mode;
                }
                self.sync_and_persist(PendingUpdate::FullConfig);
            }
        }
        ui.add_space(12.0);

        match self.studio_sub {
            StudioSub::Lighting => {
                let mut full_changed = false;
                let mut dim_changed = false;

                draw_micro_header(ui, pal, "LIGHTING MODE", "PATTERN SELECT");
                let modes = LightingMode::ALL;
                let mut mode_idx = modes
                    .iter()
                    .position(|&m| m == self.config.mode)
                    .unwrap_or(0);
                let mode_labels: Vec<String> = modes
                    .iter()
                    .map(|m| m.label().to_ascii_uppercase())
                    .collect();
                let mode_refs: Vec<&str> = mode_labels.iter().map(String::as_str).collect();
                setting_row(ui, pal, "lighting_mode", "Lighting Mode", "", |ui| {
                    if segmented_pills(ui, pal, "mode_pills", &mode_refs, &mut mode_idx) {
                        full_changed = true;
                    }
                });
                if full_changed {
                    self.config.mode = modes[mode_idx];
                    self.active_scene_name = None;
                }

                draw_micro_header(ui, pal, "BRIGHTNESS", "LED INTENSITY");
                let mut bright = self.config.brightness;
                if draw_brightness_card(ui, pal, &mut bright) {
                    dim_changed = true;
                }
                if dim_changed {
                    self.config.brightness = bright;
                }

                draw_micro_header(ui, pal, "EFFECT SPEED", "RATE");
                let anim_enabled = self.config.mode.is_visually_animated(&self.config.gradient);
                let mut speed = self.config.speed;
                let mut speed_changed = false;
                setting_row(ui, pal, "lighting_speed", "Effect Speed", "", |ui| {
                    ui.add_enabled_ui(anim_enabled, |ui| {
                        if arrow_stepper(ui, pal, &mut speed, 10, 100, 5, "% SPD") {
                            speed_changed = true;
                        }
                    });
                });
                if speed_changed {
                    self.config.speed = speed;
                    full_changed = true;
                }

                draw_micro_header(ui, pal, "LINK ALL ZONES", "GLOBAL SYNC");
                let mut link = self.config.link_zones;
                let mut link_changed = false;
                setting_row(
                    ui,
                    pal,
                    "lighting_link",
                    "Link All Zones",
                    "Sync every zone to one color.",
                    |ui| {
                        if toggle_with_status(ui, "link_zones_tog", pal, &mut link).changed() {
                            link_changed = true;
                        }
                    },
                );
                if link_changed {
                    self.config.link_zones = link;
                    if link {
                        let c1 = self.config.colors[0];
                        let c2 = self.config.colors2[0];
                        self.config.colors = [c1; MAX_ZONES];
                        self.config.colors2 = [c2; MAX_ZONES];
                    }
                    full_changed = true;
                }

                let zone_limit = self.controller_zone_limit();
                let active_count = self.active_zone_count();
                draw_micro_header(ui, pal, "DISCOVERED LIGHTING ZONES", "HARDWARE CONTROLLER");
                ui.label(
                    egui::RichText::new(format!(
                        "{active_count} ACTIVE LIGHTING ZONE(S) • {zone_limit} HARDWARE CHANNELS"
                    ))
                    .size(9.5)
                    .monospace()
                    .color(pal.text_dim),
                );
                ui.add_space(4.0);
                let is_morph = self.config.mode == LightingMode::Morph;
                for idx in 0..zone_limit {
                    if !self.config.enabled[idx] {
                        continue;
                    }
                    let zlabel = format!(
                        "[ ZN {:02} ] {}",
                        idx + 1,
                        self.config.names[idx].to_ascii_uppercase()
                    );
                    let mut arr = self.config.colors[idx].to_array();
                    let mut arr2 = self.config.colors2[idx].to_array();
                    let mut c1_changed = false;
                    let mut c2_changed = false;
                    setting_row(ui, pal, ("zone_col", idx), &zlabel, "", |ui| {
                        ui.horizontal(|ui| {
                            if ui.color_edit_button_srgb(&mut arr).changed() {
                                c1_changed = true;
                            }
                            if is_morph {
                                ui.label("->");
                                if ui.color_edit_button_srgb(&mut arr2).changed() {
                                    c2_changed = true;
                                }
                            }
                        });
                    });
                    if c1_changed {
                        let c = RgbColor::from_array(arr);
                        if self.config.link_zones {
                            self.config.colors = [c; MAX_ZONES];
                        } else {
                            self.config.colors[idx] = c;
                        }
                        self.active_scene_name = None;
                        full_changed = true;
                    }
                    if c2_changed {
                        let c = RgbColor::from_array(arr2);
                        if self.config.link_zones {
                            self.config.colors2 = [c; MAX_ZONES];
                        } else {
                            self.config.colors2[idx] = c;
                        }
                        self.active_scene_name = None;
                        full_changed = true;
                    }
                }

                if full_changed {
                    self.sync_and_persist(PendingUpdate::FullConfig);
                } else if dim_changed {
                    self.sync_and_persist(PendingUpdate::DimOnly);
                }
            }
            StudioSub::Gradient => {
                let mut changed = false;
                draw_micro_header(ui, pal, "GRADIENT PREVIEW", "LIVE SPECTRUM");
                let stops_preview = self.config.gradient.normalized_stops();
                let preview_shift = if self.config.gradient.style == GradientStyle::Flowing {
                    let dir = if self.config.gradient.reverse {
                        1.0
                    } else {
                        -1.0
                    };
                    elapsed * 0.25 * dir
                } else {
                    self.config.gradient.phase_offset
                };
                let gcard = card_frame(pal).inner_margin(8.0).show(ui, |ui| {
                    draw_gradient_bar(
                        ui,
                        &stops_preview,
                        24.0,
                        self.config.gradient.style == GradientStyle::Flowing,
                        self.config.gradient.reverse,
                        preview_shift,
                        pal.border,
                    );
                });
                paint_corner_brackets(
                    &ui.painter_at(gcard.response.rect.expand(2.0)),
                    gcard.response.rect,
                    6.0,
                    to_color32_raw(pal.accent, 170),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    draw_micro_header(ui, pal, "GRADIENT CONTROLS", "FLOW & STOPS");
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if bracket_btn(ui, pal, "APPLY", true).clicked() {
                            self.config.mode = LightingMode::Gradient;
                            self.active_scene_name = None;
                            self.sync_and_persist(PendingUpdate::FullConfig);
                            self.notice = Some(("Applied gradient lighting.".to_string(), false));
                        }
                    });
                });

                let styles = [GradientStyle::Spatial, GradientStyle::Flowing];
                let grad_labels = [
                    styles[0].label().to_ascii_uppercase(),
                    styles[1].label().to_ascii_uppercase(),
                ];
                let grad_refs: Vec<&str> = grad_labels.iter().map(String::as_str).collect();
                let mut s_idx = usize::from(self.config.gradient.style == GradientStyle::Flowing);
                let mut style_changed = false;
                setting_row(
                    ui,
                    pal,
                    "grad_style",
                    "Gradient Style",
                    "Spatial spans stops across zones; Flowing scrolls palette smoothly",
                    |ui| {
                        if segmented_pills(ui, pal, "grad_style_pills", &grad_refs, &mut s_idx) {
                            style_changed = true;
                        }
                    },
                );
                if style_changed {
                    self.config.mode = LightingMode::Gradient;
                    self.config.gradient.style = styles[s_idx];
                    changed = true;
                }

                let mut rev = self.config.gradient.reverse;
                let mut rev_changed = false;
                setting_row(
                    ui,
                    pal,
                    "grad_rev",
                    "Reverse Direction",
                    "Flip gradient stop progression from front to sides",
                    |ui| {
                        if toggle_with_status(ui, "grad_rev_tog", pal, &mut rev).changed() {
                            rev_changed = true;
                        }
                    },
                );
                if rev_changed {
                    self.config.mode = LightingMode::Gradient;
                    self.config.gradient.reverse = rev;
                    changed = true;
                }

                let mut phase_pct = (self.config.gradient.phase_offset * 100.0).round() as u8;
                let mut phase_changed = false;
                setting_row(
                    ui,
                    pal,
                    "grad_phase",
                    "Phase / Spread",
                    "Offsets how gradient stops spread across your lighting zones.",
                    |ui| {
                        if minimal_slider(ui, pal, "grad_phase_s", &mut phase_pct, 0..=100, "%") {
                            phase_changed = true;
                        }
                    },
                );
                if phase_changed {
                    self.config.mode = LightingMode::Gradient;
                    self.config.gradient.phase_offset = phase_pct as f32 / 100.0;
                    changed = true;
                }

                let mut stops_buf = self.config.gradient.stops.clone();
                let mut stops_changed = false;
                setting_row(
                    ui,
                    pal,
                    "grad_stops",
                    "Color Stops (2-4)",
                    "Customize palette endpoints and transition stops",
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if stops_buf.len() < 4
                                && bracket_btn(ui, pal, "+ STOP", false).clicked()
                            {
                                let last = *stops_buf.last().unwrap_or(&RgbColor::CYBER_MINT);
                                stops_buf.push(last);
                                stops_changed = true;
                            }
                            if stops_buf.len() > 2
                                && bracket_btn(ui, pal, "- REMOVE", false).clicked()
                            {
                                stops_buf.pop();
                                stops_changed = true;
                            }
                            for (i, stop) in stops_buf.iter_mut().enumerate() {
                                let mut arr = stop.to_array();
                                if ui.color_edit_button_srgb(&mut arr).changed() {
                                    *stop = RgbColor::from_array(arr);
                                    stops_changed = true;
                                }
                                ui.label(
                                    egui::RichText::new(format!("S{}", i + 1))
                                        .size(10.5)
                                        .monospace()
                                        .color(pal.text_muted),
                                );
                            }
                        });
                    },
                );
                if stops_changed {
                    self.config.gradient.stops = stops_buf;
                    self.config.mode = LightingMode::Gradient;
                    changed = true;
                }

                if changed {
                    self.active_scene_name = None;
                    self.sync_and_persist(PendingUpdate::FullConfig);
                }
            }
            StudioSub::Zones => self.ui_zones_section(ui, pal),
        }
    }

    fn ui_zones_section(&mut self, ui: &mut egui::Ui, pal: ThemePalette) {
        let zone_limit = self.controller_zone_limit();
        let active_count = self.active_zone_count();
        let mut full_changed = false;

        draw_micro_header(
            ui,
            pal,
            "ZONE DISCOVERY & VISIBILITY",
            "2-ZONE / 4-ZONE SETUP",
        );
        let mut show_unused = !self.hide_unused_zones;
        let mut confirm_clicked = false;
        let mut show_changed = false;
        setting_row(
            ui,
            pal,
            "zone_visibility",
            "Show Unused Zones",
            "Turn ON to reveal hidden zones for testing or re-enabling.",
            |ui| {
                ui.horizontal(|ui| {
                    if bracket_btn(ui, pal, "CONFIRM ACTIVE ZONES", true).clicked() {
                        confirm_clicked = true;
                    }
                    if toggle_with_status(ui, "show_unused_tog", pal, &mut show_unused).changed() {
                        show_changed = true;
                    }
                });
            },
        );
        if show_changed {
            self.hide_unused_zones = !show_unused;
            self.sync_and_persist(PendingUpdate::None);
        }
        if confirm_clicked {
            self.zones_confirmed = true;
            self.hide_unused_zones = true;
            self.sync_and_persist(PendingUpdate::FullConfig);
            self.notice = Some((
                format!("Confirmed {active_count} active lighting zone(s)."),
                false,
            ));
        }

        ui.add_space(4.0);
        draw_micro_header(ui, pal, "ACTIVE CHANNELS", "ZONE CONFIGURATION");

        let mut shown_rows = 0usize;
        for idx in 0..zone_limit {
            if self.hide_unused_zones && !self.config.enabled[idx] {
                continue;
            }
            shown_rows += 1;
            let zname = self.config.names[idx].clone();
            let zlabel = format!("[ ZN {:02} ] {}", idx + 1, zname.to_ascii_uppercase());
            let mut en = self.config.enabled[idx];
            let mut arr = self.config.colors[idx].to_array();
            let mut is_editing = self.editing_zone == Some(idx);
            let mut edit_buf = self.edit_name_buf.clone();
            let mut start_edit = false;
            let mut commit_edit = false;
            let mut col_changed = false;
            let mut en_changed = false;

            setting_row(
                ui,
                pal,
                ("zone_mgr", idx),
                &zlabel,
                if en {
                    "Active in lighting effects"
                } else {
                    "Unused (turn OFF Show Unused Zones to hide)"
                },
                |ui| {
                    ui.horizontal(|ui| {
                        if is_editing {
                            if bracket_btn(ui, pal, "OK", true).clicked() {
                                commit_edit = true;
                            }
                            let te = ui
                                .add(egui::TextEdit::singleline(&mut edit_buf).desired_width(96.0));
                            if te.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                commit_edit = true;
                            }
                        } else if bracket_btn(ui, pal, "RENAME", false).clicked() {
                            start_edit = true;
                        }
                        if ui.color_edit_button_srgb(&mut arr).changed() {
                            col_changed = true;
                        }
                        if animated_toggle(ui, ("zone_tog", idx), pal, &mut en).changed() {
                            en_changed = true;
                        }
                        ui.label(
                            egui::RichText::new(if en { "[ ENABLED ]" } else { "[ UNUSED ]" })
                                .size(10.0)
                                .monospace()
                                .strong()
                                .color(if en { pal.accent } else { pal.text_dim }),
                        );
                    });
                },
            );
            if is_editing {
                self.edit_name_buf = edit_buf.clone();
            }
            if start_edit {
                self.edit_name_buf = zname.clone();
                self.editing_zone = Some(idx);
                is_editing = true;
            }
            if commit_edit && is_editing {
                let t = self.edit_name_buf.trim();
                if !t.is_empty() {
                    self.config.names[idx] = t.to_string();
                    full_changed = true;
                }
                self.editing_zone = None;
            }
            if col_changed {
                let c = RgbColor::from_array(arr);
                if self.config.link_zones {
                    self.config.colors = [c; MAX_ZONES];
                } else {
                    self.config.colors[idx] = c;
                }
                full_changed = true;
            }
            if en_changed {
                self.config.enabled[idx] = en;
                full_changed = true;
            }
        }
        if shown_rows == 0 {
            ui.label(
                egui::RichText::new(
                    "All zones are marked Unused. Turn ON Show Unused Zones above to re-enable zones.",
                )
                .size(11.0)
                .color(WARN_AMBER),
            );
        }

        ui.add_space(6.0);
        draw_micro_header(ui, pal, "ZONE SCANNER TEST", "HARDWARE IDENTIFIER");
        let mut scan_clicked = None;
        let active_scan = self.scanner_active_zone.map(|(z, _)| z);
        let scan_card = card_frame(pal)
            .inner_margin(egui::Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(
                    egui::RichText::new("Zone Scanner Test")
                        .size(13.5)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.label(
                    egui::RichText::new("Click a zone below to flash the physical LED on your PC.")
                        .size(10.5)
                        .color(pal.text_muted),
                );
                ui.add_space(8.0);
                let col_count = zone_limit.max(1);
                ui.columns(col_count, |cols| {
                    for (z, col) in cols.iter_mut().enumerate().take(col_count) {
                        let active = active_scan == Some(z as u8);
                        let lbl = format!("Zone {z}");
                        let btn =
                            egui::Button::new(egui::RichText::new(lbl).size(11.5).strong().color(
                                if active {
                                    pal.accent_fg
                                } else {
                                    pal.text_primary
                                },
                            ))
                            .fill(if active { pal.accent } else { pal.surface })
                            .stroke(Stroke::new(
                                1.0,
                                if active { pal.accent } else { pal.border_hover },
                            ))
                            .corner_radius(CornerRadius::same(6))
                            .min_size(Vec2::new(col.available_width(), 28.0));
                        if col.add(btn).clicked() {
                            scan_clicked = Some(z as u8);
                        }
                    }
                });
            });
        paint_corner_brackets(
            &ui.painter_at(scan_card.response.rect.expand(2.0)),
            scan_card.response.rect,
            6.0,
            to_color32_raw(pal.accent, 165),
        );
        if let Some(z) = scan_clicked {
            self.scanner_active_zone = Some((z, Instant::now() + TEST_FLASH_DURATION));
            self.worker.test_zone(z);
            self.notice = Some((
                format!("Flashing Zone {z} ({})...", self.config.names[z as usize]),
                false,
            ));
        }

        if full_changed {
            self.sync_and_persist(PendingUpdate::FullConfig);
        }
    }

    fn ui_scenes(&mut self, ui: &mut egui::Ui, pal: ThemePalette) {
        ui.add_space(4.0);
        draw_micro_header(ui, pal, "SAVE CURRENT LIGHTING AS SCENE", "PROFILE CAPTURE");

        let mut save_clicked = false;
        let mut name_buf = self.new_preset_name.clone();
        let save_card = card_frame(pal)
            .inner_margin(egui::Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.label(
                            egui::RichText::new("Save Current Scene")
                                .size(13.5)
                                .strong()
                                .color(pal.text_primary),
                        );
                        ui.label(
                            egui::RichText::new(
                                "Save your current colors and effects as a preset.",
                            )
                            .size(10.5)
                            .color(pal.text_muted),
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if bracket_btn(ui, pal, "+ SAVE SCENE", false).clicked() {
                            save_clicked = true;
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut name_buf)
                                .hint_text("Scene name...")
                                .desired_width(156.0),
                        );
                    });
                });
            });
        paint_corner_brackets(
            &ui.painter_at(save_card.response.rect.expand(2.0)),
            save_card.response.rect,
            6.0,
            to_color32_raw(pal.accent, 175),
        );
        self.new_preset_name = name_buf;
        if save_clicked {
            let name = self.new_preset_name.trim().to_string();
            if name.is_empty() {
                self.notice = Some(("Enter a scene name.".to_string(), true));
            } else {
                self.presets.upsert_preset(&name, &self.config);
                self.presets.set_state(&self.config);
                if self.presets.save(&self.presets_path).is_ok() {
                    self.active_scene_name = Some(name.clone());
                    self.new_preset_name.clear();
                    self.notice = Some((format!("Saved scene '{name}'."), false));
                }
            }
        }
        ui.add_space(10.0);
        draw_micro_header(ui, pal, "CURATED RGB SCENES & PROFILES", "PRESET GALLERY");

        let entries: Vec<(String, crate::presets::PresetEntry)> = self
            .presets
            .presets
            .iter()
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();

        for (row_idx, pair) in entries.chunks(2).enumerate() {
            ui.columns(2, |cols| {
                for (i, (name, entry)) in pair.iter().enumerate() {
                    let sc_num = row_idx * 2 + i + 1;
                    let active = self.active_scene_name.as_deref() == Some(name.as_str());
                    let col = &mut cols[i];
                    let card = egui::Frame::new()
                        .fill(if active { pal.accent_bg } else { pal.card })
                        .stroke(Stroke::new(
                            if active { 1.5 } else { 1.0 },
                            if active { pal.accent } else { pal.border },
                        ))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(12.0)
                        .show(col, |ui| {
                            ui.set_width(ui.available_width());
                            let stops = entry.preview_stops();
                            draw_gradient_bar(ui, &stops, 15.0, false, false, 0.0, pal.border);
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if bracket_btn(
                                            ui,
                                            pal,
                                            if active { "ACTIVE" } else { "APPLY" },
                                            active,
                                        )
                                        .clicked()
                                            && let Ok(cfg) = entry.to_config()
                                        {
                                            self.apply_scene(name, cfg);
                                        }
                                        if !PresetsFile::is_builtin_preset(name)
                                            && bracket_btn(ui, pal, "DEL", false).clicked()
                                            && self.presets.delete_preset(name).is_ok()
                                        {
                                            if active {
                                                self.active_scene_name = None;
                                            }
                                            let _ = self.presets.save(&self.presets_path);
                                            self.notice =
                                                Some((format!("Deleted scene '{name}'."), false));
                                        }
                                        ui.with_layout(
                                            egui::Layout::top_down(egui::Align::LEFT),
                                            |ui| {
                                                ui.set_width(ui.available_width());
                                                ui.label(
                                                    egui::RichText::new(format!(
                                                        "[ SC {sc_num:02} ]"
                                                    ))
                                                    .size(9.5)
                                                    .monospace()
                                                    .strong()
                                                    .color(if active {
                                                        pal.accent
                                                    } else {
                                                        pal.text_dim
                                                    }),
                                                );
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(name)
                                                            .size(13.5)
                                                            .strong()
                                                            .color(pal.text_primary),
                                                    )
                                                    .truncate(),
                                                );
                                                let sub = match entry.mode {
                                                    LightingMode::Gradient => {
                                                        match entry.gradient_style {
                                                            GradientStyle::Flowing => {
                                                                "DYNAMIC // FLOWING"
                                                            }
                                                            GradientStyle::Spatial => {
                                                                "SPATIAL // STATIC"
                                                            }
                                                        }
                                                    }
                                                    LightingMode::Spectrum => {
                                                        "ANIMATED // SPECTRUM"
                                                    }
                                                    LightingMode::Wave => "ANIMATED // WAVE",
                                                    LightingMode::Pulse => "HARDWARE // PULSE",
                                                    LightingMode::Morph => "HARDWARE // MORPH",
                                                    LightingMode::Static => "HARDWARE // STATIC",
                                                    LightingMode::Off => "SYSTEM // OFF",
                                                };
                                                ui.add(
                                                    egui::Label::new(
                                                        egui::RichText::new(sub)
                                                            .size(9.5)
                                                            .monospace()
                                                            .color(pal.text_muted),
                                                    )
                                                    .truncate(),
                                                );
                                            },
                                        );
                                    },
                                );
                            });
                        });
                    if active {
                        paint_corner_brackets(
                            &col.painter_at(card.response.rect.expand(2.0)),
                            card.response.rect,
                            6.0,
                            pal.accent,
                        );
                    }
                }
            });
            ui.add_space(8.0);
        }
    }

    fn ui_fans(&mut self, ui: &mut egui::Ui, pal: ThemePalette, tel: &FanTelemetry) {
        let mut fan_changed = false;
        let mut enable_custom_curve = false;
        let now = Instant::now();
        let fan_auto_only =
            tel.status == FanStatus::Connected && !tel.capabilities.supports_manual_boost;

        ui.add_space(4.0);

        let prof_items: Vec<(String, String, bool)> = self
            .fan_config
            .profiles
            .iter()
            .map(|p| {
                let is_act = self.fan_config.active && self.fan_config.active_profile == p.name;
                let sub = if p.kind == FanProfileKind::MaxCool {
                    "100% Speed".to_string()
                } else {
                    format!("Smooth {}°C", p.hysteresis_c)
                };
                (p.name.clone(), sub, is_act)
            })
            .collect();
        let refs: Vec<(&str, &str, bool)> = prof_items
            .iter()
            .map(|(n, s, a)| (n.as_str(), s.as_str(), *a))
            .collect();
        if let Some(idx) = segmented_preset_strip(ui, pal, "fans_strip", &refs) {
            let name = prof_items[idx].0.clone();
            let _ = self.fan_config.select_profile(&name);
            self.fan_profile_modal = None;
            enable_custom_curve = true;
            fan_changed = true;
        }
        ui.add_space(2.0);

        match self.fans_sub {
            FansSub::Curves => {
                draw_micro_header(ui, pal, "FAN CONTROL MODE", "CURVE OVERRIDE");
                let mut active_flag = self.fan_config.active && !fan_auto_only;
                let mut flag_changed = false;
                let mode_desc = if fan_auto_only {
                    format!(
                        "BIOS {} is Auto-Only; custom curves are disabled on this firmware.",
                        tel.capabilities.wmi_interface
                    )
                } else {
                    "Turn off for automatic fan control.".to_string()
                };
                setting_row(
                    ui,
                    pal,
                    "fan_curve_active",
                    "Custom Fan Curve",
                    &mode_desc,
                    |ui| {
                        if fan_auto_only {
                            readout_pill(ui, pal, "AUTO-ONLY", WARN_AMBER);
                        } else if toggle_with_status(ui, "fan_act_tog", pal, &mut active_flag)
                            .changed()
                        {
                            flag_changed = true;
                        }
                    },
                );
                if flag_changed {
                    self.fan_config.active = active_flag;
                    if !active_flag {
                        self.fan_worker.lock().unwrap().reset_to_bios_auto();
                        self.notice = Some((
                            "Custom Fan Curve OFF — restored BIOS Automatic (0xA0).".to_string(),
                            false,
                        ));
                    } else {
                        self.notice = Some((
                            format!(
                                "Custom Fan Curve ON — applying '{}'.",
                                self.fan_config.active_profile
                            ),
                            false,
                        ));
                    }
                    fan_changed = true;
                }

                let sensor_pairs: Vec<(u32, i32)> = tel
                    .sensors
                    .iter()
                    .map(|s| (s.sensor_id, s.temp_c))
                    .collect();
                let available_sensors: Vec<(u32, String)> = if tel.sensors.is_empty() {
                    vec![
                        (257, sensor_display_name(257)),
                        (259, sensor_display_name(259)),
                        (262, sensor_display_name(262)),
                    ]
                } else {
                    tel.sensors
                        .iter()
                        .map(|s| (s.sensor_id, s.name.clone()))
                        .collect()
                };
                let eval_target = evaluate_fan_target_boost_with_smoothing(
                    &self.fan_config,
                    self.selected_fan_idx,
                    &sensor_pairs,
                    None,
                    now,
                );

                let num_fans = self
                    .fan_config
                    .active_profile_ref()
                    .map(|p| p.fans.len())
                    .unwrap_or(0);
                if num_fans > 0 {
                    ui.horizontal(|ui| {
                        draw_micro_header(ui, pal, "TARGET FAN CHANNEL", "HARDWARE SELECTION");
                        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                            let cal_lbl = if fan_auto_only {
                                "AUTO ONLY"
                            } else if tel.calibrating {
                                "CALIBRATING..."
                            } else {
                                "CALIBRATE FANS"
                            };
                            if bracket_btn(ui, pal, cal_lbl, tel.calibrating).clicked()
                                && !tel.calibrating
                                && !fan_auto_only
                            {
                                self.fan_worker.lock().unwrap().calibrate_fans();
                                self.notice = Some((
                                    "Calibrating max fan RPMs (ramping fans to 100% for ~3s)..."
                                        .to_string(),
                                    false,
                                ));
                            }
                        });
                    });
                    if self.selected_fan_idx >= num_fans {
                        self.selected_fan_idx = 0;
                    }
                    let fan_labels: Vec<String> = (0..num_fans)
                        .map(|i| clean_fan_title(i, &format!("Fan {i}")).to_ascii_uppercase())
                        .collect();
                    let fan_refs: Vec<&str> = fan_labels.iter().map(String::as_str).collect();
                    let mut sel_f = self.selected_fan_idx;
                    if full_width_slanted_bar(ui, pal, "fan_sel_bar", &fan_refs, &mut sel_f) {
                        self.selected_fan_idx = sel_f;
                        self.selected_sensor_idx = 0;
                        self.dragging_curve_node = None;
                    }
                    ui.add_space(2.0);
                }
                let _ = eval_target;

                let fan_idx = self.selected_fan_idx;
                let mut sel_sensor_idx = self.selected_sensor_idx;
                let mut drag_node = self.dragging_curve_node;

                if let Some(prof) = self.fan_config.active_profile_mut()
                    && fan_idx < prof.fans.len()
                {
                    if prof.kind != FanProfileKind::MaxCool {
                        let fan_cfg = &mut prof.fans[fan_idx];
                        if !fan_cfg.curves.is_empty() {
                            if sel_sensor_idx >= fan_cfg.curves.len() {
                                sel_sensor_idx = 0;
                            }
                            let cur_sid = fan_cfg.linked_sensor_id;
                            let sensor_options: Vec<(u32, String, String)> =
                                if fan_cfg.curves.len() > 1 {
                                    fan_cfg
                                        .curves
                                        .iter()
                                        .map(|sc| {
                                            (
                                                sc.sensor_id,
                                                sc.sensor_label.clone(),
                                                short_sensor_pill(sc.sensor_id, &sc.sensor_label)
                                                    .to_ascii_uppercase(),
                                            )
                                        })
                                        .collect()
                                } else {
                                    available_sensors
                                        .iter()
                                        .map(|(sid, sname)| {
                                            (
                                                *sid,
                                                sname.clone(),
                                                short_sensor_pill(*sid, sname).to_ascii_uppercase(),
                                            )
                                        })
                                        .collect()
                                };
                            let mut pill_idx = if fan_cfg.curves.len() > 1 {
                                sel_sensor_idx
                            } else {
                                sensor_options
                                    .iter()
                                    .position(|(sid, _, _)| *sid == cur_sid)
                                    .unwrap_or(0)
                            };
                            let pill_refs: Vec<&str> = sensor_options
                                .iter()
                                .map(|(_, _, short)| short.as_str())
                                .collect();
                            draw_micro_header(
                                ui,
                                pal,
                                "LINKED TEMPERATURE SENSOR",
                                "SOURCE TELEMETRY",
                            );
                            if full_width_slanted_bar(
                                ui,
                                pal,
                                "sensor_bar",
                                &pill_refs,
                                &mut pill_idx,
                            ) && let Some((sid, full_lbl, _)) = sensor_options.get(pill_idx)
                            {
                                if fan_cfg.curves.len() > 1 {
                                    sel_sensor_idx = pill_idx;
                                    fan_cfg.linked_sensor_id = *sid;
                                    drag_node = None;
                                } else {
                                    fan_cfg.linked_sensor_id = *sid;
                                    fan_cfg.curves[0].sensor_id = *sid;
                                    fan_cfg.curves[0].sensor_label = full_lbl.clone();
                                }
                                fan_changed = true;
                            }
                            ui.add_space(2.0);
                        }

                        draw_micro_header(ui, pal, "SMOOTHING", "THERMAL HYSTERESIS");
                        let mut hyst = prof.hysteresis_c;
                        setting_row(
                            ui,
                            pal,
                            "fan_hyst",
                            "Smoothing",
                            "Prevents rapid fan speed swings.",
                            |ui| {
                                if arrow_stepper(ui, pal, &mut hyst, 0, 10, 1, " °C") {
                                    prof.hysteresis_c = hyst;
                                    fan_changed = true;
                                }
                            },
                        );

                        draw_micro_header(ui, pal, "RESPONSE DELAY", "SIGNAL DAMPENING");
                        let delay_sec = prof.response_delay_ms as f32 / 1000.0;
                        let mut norm = (delay_sec / 5.0).clamp(0.0, 1.0);
                        let ro = format!("{delay_sec:.2} s");
                        if draw_slider_card(
                            ui,
                            pal,
                            "fan_delay_card",
                            "Response Delay",
                            &ro,
                            &mut norm,
                            false,
                            false,
                        ) {
                            let snapped = ((norm * 5.0) * 4.0).round() / 4.0;
                            prof.response_delay_ms = (snapped * 1000.0).round() as u32;
                            fan_changed = true;
                        }
                    }

                    ui.add_space(1.0);
                    let prof_hyst = prof.hysteresis_c;
                    let curve_card = card_frame(pal).inner_margin(8.0).show(ui, |ui| {
                        draw_micro_header(ui, pal, "FAN CURVE", "DRAG TO EDIT NODES");
                        if prof.kind == FanProfileKind::MaxCool {
                            ui.label(
                                egui::RichText::new("Max Cool locks all fans to 100% speed.")
                                    .size(12.0)
                                    .color(pal.text_primary),
                            );
                            ui.add_space(4.0);
                            let mut flat = vec![CurvePoint::new(0, 100), CurvePoint::new(100, 100)];
                            draw_fan_curve_plot(
                                ui,
                                pal,
                                &mut flat,
                                tel.sensors.first().map(|s| s.temp_c),
                                100,
                                0,
                                false,
                                &mut drag_node,
                            );
                        } else if !prof.fans[fan_idx].curves.is_empty() {
                            let s_idx = sel_sensor_idx.min(prof.fans[fan_idx].curves.len() - 1);
                            let sid = prof.fans[fan_idx].curves[s_idx].sensor_id;
                            let live_t = tel
                                .sensors
                                .iter()
                                .find(|s| s.sensor_id == sid)
                                .map(|s| s.temp_c);

                            let mut shape_idx =
                                detect_curve_shape_idx(&prof.fans[fan_idx].curves[s_idx].points);
                            ui.horizontal(|ui| {
                                let shape_labels =
                                    ["FLAT", "QUIET", "BALANCED", "AGGRESSIVE", "MANUAL"];
                                if curve_shape_pills(ui, pal, &shape_labels, &mut shape_idx)
                                    && shape_idx < 4
                                {
                                    prof.fans[fan_idx].curves[s_idx].points =
                                        curve_shape_points(shape_idx);
                                    prof.fans[fan_idx].manual_override = None;
                                    drag_node = None;
                                    fan_changed = true;
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new("Double-click to add point")
                                                .size(10.0)
                                                .color(pal.text_dim),
                                        );
                                    },
                                );
                            });
                            ui.add_space(4.0);
                            if draw_fan_curve_plot(
                                ui,
                                pal,
                                &mut prof.fans[fan_idx].curves[s_idx].points,
                                live_t,
                                eval_target,
                                prof_hyst,
                                true,
                                &mut drag_node,
                            ) {
                                fan_changed = true;
                            }

                            ui.add_space(6.0);
                            let pts = &mut prof.fans[fan_idx].curves[s_idx].points;
                            let pts_len = pts.len();
                            let mut rem = None;
                            let mut chip_edit = false;
                            let mut add_point = false;

                            let total_cells = pts_len + usize::from(pts_len < 12);
                            let num_rows = total_cells.div_ceil(4);
                            for row in 0..num_rows {
                                ui.columns(4, |cols| {
                                    for (c, col) in cols.iter_mut().enumerate().take(4) {
                                        let cell_idx = row * 4 + c;
                                        if cell_idx < pts_len {
                                            let pt = &mut pts[cell_idx];
                                            egui::Frame::new()
                                                .fill(pal.surface)
                                                .stroke(Stroke::new(1.0, pal.border))
                                                .corner_radius(CornerRadius::same(6))
                                                .inner_margin(egui::Margin::symmetric(5, 3))
                                                .show(col, |ui| {
                                                    ui.set_width(ui.available_width());
                                                    ui.spacing_mut().interact_size.x = 26.0;
                                                    ui.spacing_mut().item_spacing.x = 2.0;
                                                    ui.horizontal(|ui| {
                                                        let mut tc = pt.temp_c;
                                                        let mut bp = pt.boost_pct;
                                                        if ui
                                                            .add(
                                                                egui::DragValue::new(&mut tc)
                                                                    .range(0..=100)
                                                                    .speed(0.4)
                                                                    .suffix("°C"),
                                                            )
                                                            .changed()
                                                        {
                                                            pt.temp_c = tc;
                                                            chip_edit = true;
                                                        }
                                                        ui.label(
                                                            egui::RichText::new("->")
                                                                .size(9.5)
                                                                .color(pal.text_muted),
                                                        );
                                                        if ui
                                                            .add(
                                                                egui::DragValue::new(&mut bp)
                                                                    .range(0..=100)
                                                                    .speed(0.4)
                                                                    .suffix("%"),
                                                            )
                                                            .changed()
                                                        {
                                                            pt.boost_pct = bp;
                                                            chip_edit = true;
                                                        }
                                                        if pts_len > 2 {
                                                            ui.with_layout(
                                                                egui::Layout::right_to_left(
                                                                    egui::Align::Center,
                                                                ),
                                                                |ui| {
                                                                    if ui
                                                                        .small_button("x")
                                                                        .clicked()
                                                                    {
                                                                        rem = Some(cell_idx);
                                                                    }
                                                                },
                                                            );
                                                        }
                                                    });
                                                });
                                        } else if cell_idx == pts_len && pts_len < 12 {
                                            let add_btn = egui::Button::new(
                                                egui::RichText::new("[ + POINT ]")
                                                    .size(10.5)
                                                    .monospace()
                                                    .strong()
                                                    .color(pal.accent),
                                            )
                                            .fill(pal.surface)
                                            .stroke(Stroke::new(1.0, pal.border_hover))
                                            .corner_radius(CornerRadius::same(6))
                                            .min_size(Vec2::new(col.available_width(), 27.0));
                                            if col.add(add_btn).clicked() {
                                                add_point = true;
                                            }
                                        }
                                    }
                                });
                                if row + 1 < num_rows {
                                    ui.add_space(4.0);
                                }
                            }
                            if add_point {
                                let last = pts.last().copied().unwrap_or(CurvePoint::new(50, 50));
                                pts.push(CurvePoint::new(
                                    last.temp_c.saturating_add(5).min(100),
                                    last.boost_pct,
                                ));
                                chip_edit = true;
                            }
                            if let Some(ri) = rem {
                                pts.remove(ri);
                                chip_edit = true;
                            }
                            if chip_edit {
                                pts.sort_by_key(|p| (p.temp_c, p.boost_pct));
                                fan_changed = true;
                            }
                        }
                    });
                    paint_corner_brackets(
                        &ui.painter_at(curve_card.response.rect.expand(2.0)),
                        curve_card.response.rect,
                        7.0,
                        to_color32_raw(pal.accent, 175),
                    );
                }

                self.selected_sensor_idx = sel_sensor_idx;
                self.dragging_curve_node = drag_node;
            }
            FansSub::Profiles => {
                draw_micro_header(ui, pal, "FAN PROFILES", "PRESET MANAGEMENT");
                let active_is_builtin = self
                    .fan_config
                    .active_profile_ref()
                    .is_none_or(|p| p.builtin);
                let cur_name = self.fan_config.active_profile.clone();
                let mut open_action = None;
                let mut do_import = false;

                setting_row(
                    ui,
                    pal,
                    "prof_manage",
                    "Fan Profiles",
                    "Create, rename, or import saved fan curves.",
                    |ui| {
                        ui.horizontal_wrapped(|ui| {
                            if bracket_btn(ui, pal, "IMPORT ALIENFAN", false).clicked() {
                                do_import = true;
                            }
                            if ui
                                .add_enabled(
                                    !active_is_builtin,
                                    egui::Button::new(
                                        egui::RichText::new("[ DELETE ]")
                                            .size(10.5)
                                            .monospace()
                                            .strong()
                                            .color(pal.text_primary),
                                    )
                                    .fill(pal.surface),
                                )
                                .clicked()
                            {
                                open_action = Some(FanProfileAction::ConfirmDelete);
                            }
                            if ui
                                .add_enabled(
                                    !active_is_builtin,
                                    egui::Button::new(
                                        egui::RichText::new("[ RENAME ]")
                                            .size(10.5)
                                            .monospace()
                                            .strong()
                                            .color(pal.text_primary),
                                    )
                                    .fill(pal.surface),
                                )
                                .clicked()
                            {
                                open_action = Some(FanProfileAction::Rename);
                            }
                            if bracket_btn(ui, pal, "+ NEW", true).clicked() {
                                open_action = Some(FanProfileAction::Create);
                            }
                        });
                    },
                );
                if let Some(act) = open_action {
                    self.fan_profile_input = match act {
                        FanProfileAction::Create => "Custom".to_string(),
                        _ => cur_name,
                    };
                    self.fan_profile_modal = Some(act);
                }
                if do_import {
                    match import_alienfan_from_registry() {
                        Ok((prof, pwr)) => {
                            let name = self.fan_config.upsert_imported_profile(prof);
                            self.fan_config.last_power_stage = pwr;
                            fan_changed = true;
                            self.notice = Some((format!("Imported '{name}' profile."), false));
                        }
                        Err(err) => self.notice = Some((err, true)),
                    }
                }

                if let Some(action) = self.fan_profile_modal {
                    ui.add_space(6.0);
                    card_frame(pal).show(ui, |ui| match action {
                        FanProfileAction::Create | FanProfileAction::Rename => {
                            ui.horizontal(|ui| {
                                ui.label(if action == FanProfileAction::Create {
                                    "New name:"
                                } else {
                                    "Rename:"
                                });
                                ui.add(
                                    egui::TextEdit::singleline(&mut self.fan_profile_input)
                                        .desired_width(180.0),
                                );
                                if bracket_btn(ui, pal, "SAVE", true).clicked() {
                                    let res = if action == FanProfileAction::Create {
                                        self.fan_config.create_profile(&self.fan_profile_input)
                                    } else {
                                        self.fan_config
                                            .rename_active_profile(&self.fan_profile_input)
                                    };
                                    match res {
                                        Ok(n) => {
                                            fan_changed = true;
                                            self.fan_profile_modal = None;
                                            self.notice =
                                                Some((format!("Saved profile '{n}'."), false));
                                        }
                                        Err(e) => self.notice = Some((e, true)),
                                    }
                                }
                                if bracket_btn(ui, pal, "CANCEL", false).clicked() {
                                    self.fan_profile_modal = None;
                                }
                            });
                        }
                        FanProfileAction::ConfirmDelete => {
                            ui.horizontal(|ui| {
                                ui.label(format!("Delete '{}'?", self.fan_config.active_profile));
                                if bracket_btn(ui, pal, "CONFIRM DELETE", true).clicked()
                                    && let Ok(rem) = self.fan_config.delete_active_profile()
                                {
                                    fan_changed = true;
                                    self.fan_profile_modal = None;
                                    self.notice = Some((format!("Deleted '{rem}'."), false));
                                }
                                if bracket_btn(ui, pal, "CANCEL", false).clicked() {
                                    self.fan_profile_modal = None;
                                }
                            });
                        }
                    });
                }

                ui.add_space(6.0);
                draw_micro_header(ui, pal, "MANUAL OVERRIDE", "PER-CHANNEL TEST");
                let mut test_idx = None;
                if let Some(prof) = self.fan_config.active_profile_mut() {
                    for idx in 0..prof.fans.len() {
                        let fname = clean_fan_title(idx, &prof.fans[idx].name);
                        let max_b = prof.fans[idx].max_boost.min(100);
                        let fc = &mut prof.fans[idx];
                        let mut is_man = fc.manual_override.is_some();
                        let mut man_pct = fc.manual_override.unwrap_or(45);
                        let mut tog_changed = false;
                        let mut step_changed = false;
                        let mut do_test = false;

                        setting_row(
                            ui,
                            pal,
                            ("prof_fan_test", idx),
                            &fname,
                            "Test at full speed or set a fixed fan speed.",
                            |ui| {
                                ui.horizontal(|ui| {
                                    let testing_this =
                                        tel.fans.get(idx).is_some_and(|f| f.testing_100);
                                    let btn_lbl = if testing_this {
                                        "STOP TEST"
                                    } else {
                                        "TEST 100%"
                                    };
                                    if bracket_btn(ui, pal, btn_lbl, testing_this).clicked() {
                                        do_test = true;
                                    }
                                    if toggle_with_status(ui, ("man_tog", idx), pal, &mut is_man)
                                        .changed()
                                    {
                                        tog_changed = true;
                                    }
                                    if is_man
                                        && arrow_stepper(ui, pal, &mut man_pct, 0, max_b, 5, "%")
                                    {
                                        step_changed = true;
                                    }
                                });
                            },
                        );
                        if tog_changed {
                            fc.manual_override = if is_man { Some(man_pct) } else { None };
                            fan_changed = true;
                            enable_custom_curve = true;
                        } else if step_changed {
                            fc.manual_override = Some(man_pct);
                            fan_changed = true;
                            enable_custom_curve = true;
                        }
                        if do_test {
                            test_idx = Some(idx);
                        }
                    }
                }
                if let Some(idx) = test_idx {
                    let was_testing = tel.fans.get(idx).is_some_and(|f| f.testing_100);
                    let fname = clean_fan_title(idx, &format!("Fan {idx}"));
                    self.fan_worker.lock().unwrap().test_fan_100(idx);
                    self.notice = Some((
                        if was_testing {
                            format!("Stopped {fname} test; restoring previous fan state.")
                        } else {
                            format!("Testing {fname} at 100% (8s)...")
                        },
                        false,
                    ));
                }
            }
            FansSub::Sensors => {
                self.ui_fan_sensors_section(ui, pal, tel, &mut fan_changed, true);
            }
        }

        if fan_changed {
            if enable_custom_curve {
                self.fan_config.active = true;
            }
            self.sync_fan_and_persist();
        }
    }

    fn ui_fan_sensors_section(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        tel: &FanTelemetry,
        fan_changed: &mut bool,
        include_power_mode: bool,
    ) {
        draw_micro_header(ui, pal, "TEMPERATURE SENSORS", "LIVE READOUTS");
        for s in &tel.sensors {
            let stitle = clean_sensor_title(s.sensor_id, &s.name).to_ascii_uppercase();
            let icon_kind = if s.sensor_id == SENSOR_ID_NVIDIA_GPU {
                RowIconKind::Gpu
            } else {
                RowIconKind::Temp
            };
            icon_setting_row(
                ui,
                pal,
                ("sens_row", s.sensor_id),
                icon_kind,
                &stitle,
                "",
                |ui| {
                    readout_pill(
                        ui,
                        pal,
                        &format!("{} °C", s.temp_c),
                        temp_color(s.temp_c, pal.accent),
                    );
                },
            );
        }

        ui.add_space(4.0);
        draw_micro_header(ui, pal, "FAN CHANNELS", "RPM TELEMETRY");
        let fan_auto_only =
            tel.status == FanStatus::Connected && !tel.capabilities.supports_manual_boost;
        let mut test_req = None;
        for f in &tel.fans {
            let ftitle = clean_fan_title(f.fan_index, &f.name).to_ascii_uppercase();
            icon_setting_row(
                ui,
                pal,
                ("fan_tel_row", f.fan_index),
                RowIconKind::Fan,
                &ftitle,
                &format!("Target {}%", f.target_boost),
                |ui| {
                    ui.horizontal(|ui| {
                        let testing_this = f.testing_100;
                        let btn_lbl = if fan_auto_only {
                            "AUTO ONLY"
                        } else if testing_this {
                            "STOP TEST"
                        } else {
                            "TEST 100%"
                        };
                        if bracket_btn(ui, pal, btn_lbl, testing_this).clicked() && !fan_auto_only {
                            test_req = Some(f.fan_index);
                        }
                        ui.add_space(10.0);
                        let rpm_txt = if f.max_rpm > 0 {
                            format!("{} / {} RPM", f.rpm, f.max_rpm)
                        } else {
                            format!("{} RPM", f.rpm)
                        };
                        readout_pill(ui, pal, &rpm_txt, pal.accent);
                    });
                },
            );
        }
        if let Some(idx) = test_req {
            let was_testing = tel.fans.get(idx).is_some_and(|f| f.testing_100);
            let fname = clean_fan_title(idx, &format!("Fan {idx}"));
            self.fan_worker.lock().unwrap().test_fan_100(idx);
            self.notice = Some((
                if was_testing {
                    format!("Stopped {fname} test; restoring previous fan state.")
                } else {
                    format!("Testing {fname} at 100% (8s)...")
                },
                false,
            ));
        }

        if include_power_mode && !tel.power_modes.is_empty() {
            ui.add_space(4.0);
            draw_micro_header(ui, pal, "THERMAL PROFILE", "FIRMWARE MODE");
            self.ui_power_mode_row(ui, pal, tel, fan_changed);
        }
    }

    fn ui_power_mode_row(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        tel: &FanTelemetry,
        fan_changed: &mut bool,
    ) {
        if tel.power_modes.is_empty() {
            return;
        }
        let mut pwr_click = None;
        setting_row(ui, pal, "bios_pwr_modes", "Power Mode", "", |ui| {
            ui.horizontal_wrapped(|ui| {
                for &pid in &tel.power_modes {
                    let is_act = tel.active_power_mode == Some(pid);
                    let lbl = match pid {
                        0 => "Manual".to_string(),
                        0xA0 => "Balanced".to_string(),
                        0xA1 => "Performance".to_string(),
                        0xA3 => "Quiet".to_string(),
                        0xAB => "G-Mode".to_string(),
                        o => format!("Mode {o}"),
                    };
                    let btn =
                        egui::Button::new(egui::RichText::new(lbl).size(11.0).color(if is_act {
                            pal.accent_fg
                        } else {
                            pal.text_primary
                        }))
                        .fill(if is_act {
                            pal.accent
                        } else {
                            pal.surface
                        });
                    if ui.add(btn).clicked() {
                        pwr_click = Some(pid);
                    }
                }
            });
        });
        if let Some(pid) = pwr_click {
            self.fan_config.last_power_stage = pid;
            self.fan_worker.lock().unwrap().set_power_mode(pid);
            *fan_changed = true;
        }
    }

    fn ui_system(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        conn: &ConnectionStatus,
        tel: &FanTelemetry,
    ) {
        ui.add_space(4.0);
        draw_micro_header(ui, pal, "HARDWARE DETECTION", "SYSTEM IDENTITY");
        let id_card = card_frame(pal)
            .inner_margin(egui::Margin::symmetric(12, 9))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    let info_w = (ui.available_width() - 128.0).max(180.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(info_w, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            let active_z = self.display_zone_count();
                            let hw_headline = match conn {
                                ConnectionStatus::Connected {
                                    caps,
                                    elc: Some(elc),
                                    fw: Some((maj, min, pat)),
                                } => {
                                    format!(
                                        "{} • {} • Platform 0x{:04X} • FW v{maj}.{min}.{pat} • {active_z} Zones",
                                        tel.system_identity.model,
                                        caps.api_version.code(),
                                        elc.platform_id
                                    )
                                }
                                ConnectionStatus::Connected {
                                    caps,
                                    elc: Some(elc),
                                    fw: None,
                                } => format!(
                                    "{} • {} • Platform 0x{:04X} • {active_z} Zones",
                                    tel.system_identity.model,
                                    caps.api_version.code(),
                                    elc.platform_id
                                ),
                                ConnectionStatus::Connected {
                                    caps,
                                    elc: None,
                                    fw: _,
                                } => format!(
                                    "{} • {} • {} • {active_z} Zones",
                                    tel.system_identity.model,
                                    caps.api_version.code(),
                                    caps.device_profile
                                ),
                                _ => format!(
                                    "{} — {} • {active_z} Active Zones",
                                    tel.system_identity.manufacturer, tel.system_identity.model
                                ),
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(hw_headline)
                                        .size(13.0)
                                        .strong()
                                        .color(pal.text_primary),
                                )
                                .wrap(),
                            );
                            let wmi_str = if tel.system_identity.acpi_wmi_ready {
                                format!(
                                    "WMI: {} ({})",
                                    tel.capabilities.wmi_interface,
                                    tel.capabilities.control_mode.label()
                                )
                            } else {
                                "ACPI/WMI Thermal Interface: Unavailable".to_string()
                            };
                            let usb_str = match conn {
                                ConnectionStatus::Connected {
                                    caps,
                                    elc: Some(elc),
                                    ..
                                } => {
                                    let id_str = caps
                                        .vid_pid
                                        .map(|(v, p)| format!("{v:04X}:{p:04X}"))
                                        .unwrap_or_else(|| "HID".to_string());
                                    format!(
                                        "{} ({id_str}): Platform 0x{:04X} • {active_z} Zones • Per-Zone: {} • HW Dim: {} • NVM: {}",
                                        caps.api_version.code(),
                                        elc.platform_id,
                                        if caps.supports_per_zone_effects { "Yes" } else { "No" },
                                        if caps.supports_hw_brightness { "Yes" } else { "No" },
                                        if caps.supports_nvm_save && caps.is_verified() { "Yes" } else { "Locked" },
                                    )
                                }
                                ConnectionStatus::Connected {
                                    caps, elc: None, ..
                                } => {
                                    let id_str = caps
                                        .vid_pid
                                        .map(|(v, p)| format!("{v:04X}:{p:04X}"))
                                        .unwrap_or_else(|| "ACPI".to_string());
                                    format!(
                                        "{} ({id_str}): {} • {active_z} Zones • Per-Zone: {} • HW Dim: {} • NVM: Locked",
                                        caps.api_version.code(),
                                        caps.device_profile,
                                        if caps.supports_per_zone_effects { "Yes" } else { "No" },
                                        if caps.supports_hw_brightness { "Yes" } else { "No" },
                                    )
                                }
                                ConnectionStatus::AwccBlocked(_) => {
                                    "USB HID: Blocked by competing app".to_string()
                                }
                                ConnectionStatus::SafeHalted(err) => {
                                    format!("USB HID: Halted safely ({err})")
                                }
                                ConnectionStatus::Connecting => "USB HID: Connecting".to_string(),
                                ConnectionStatus::Disconnected(_) => "USB HID: Offline".to_string(),
                            };
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(format!("{wmi_str} • {usb_str}"))
                                        .size(10.5)
                                        .color(pal.text_muted),
                                )
                                .wrap(),
                            );
                        },
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let hw_verified = match conn.connected_caps() {
                            Some(caps) => caps.is_verified() && tel.system_identity.is_verified,
                            None => tel.system_identity.is_verified,
                        };
                        let (badge_txt, badge_col) = if matches!(conn, ConnectionStatus::SafeHalted(_))
                        {
                            ("[ HALTED ]", STATUS_RED)
                        } else if let Some(caps) = conn.connected_caps() {
                            if hw_verified {
                                ("[ VERIFIED ]", STATUS_GREEN)
                            } else {
                                (
                                    match caps.verification_status.badge() {
                                        "UNSUPPORTED" => "[ UNSUPPORTED ]",
                                        _ => "[ EXPERIMENTAL ]",
                                    },
                                    WARN_AMBER,
                                )
                            }
                        } else {
                            (
                                match tel.system_identity.status_badge {
                                    "Detected" => "[ DETECTED ]",
                                    "Fallback" => "[ FALLBACK ]",
                                    _ => "[ DETECTING ]",
                                },
                                pal.accent,
                            )
                        };
                        readout_pill(ui, pal, badge_txt, badge_col);
                    });
                });
            });
        paint_corner_brackets(
            &ui.painter_at(id_card.response.rect.expand(2.0)),
            id_card.response.rect,
            6.0,
            to_color32_raw(pal.accent, 180),
        );
        ui.add_space(6.0);
        draw_micro_header(ui, pal, "SYSTEM CONTROLLERS", "HARDWARE STATUS");

        let active_z = self.display_zone_count();
        let (hid_title, hid_sub, hid_badge) = match conn {
            ConnectionStatus::Connected { caps, elc, .. } => (
                format!("LIGHTING CONTROLLER ({})", caps.api_version.code()),
                elc.map(|c| {
                    format!(
                        "{} • Platform 0x{:04X} • {active_z} Zones",
                        caps.device_profile, c.platform_id
                    )
                })
                .unwrap_or_else(|| format!("{} • {active_z} Zones", caps.device_profile)),
                if caps.is_verified() {
                    "VERIFIED"
                } else {
                    caps.verification_status.badge()
                },
            ),
            ConnectionStatus::Connecting => (
                "LIGHTING CONTROLLER".to_string(),
                "Connecting...".to_string(),
                "WAITING",
            ),
            ConnectionStatus::AwccBlocked(_) => (
                "LIGHTING CONTROLLER".to_string(),
                "Close Alienware Command Center / competing RGB app to unlock lighting."
                    .to_string(),
                "PAUSED",
            ),
            ConnectionStatus::SafeHalted(reason) => (
                "LIGHTING CONTROLLER".to_string(),
                format!("Halted safely on HID error ({reason}). Click Reconnect to retry."),
                "HALTED",
            ),
            ConnectionStatus::Disconnected(_) => (
                "LIGHTING CONTROLLER".to_string(),
                "Lighting controller unavailable.".to_string(),
                "OFFLINE",
            ),
        };

        icon_setting_row(
            ui,
            pal,
            "sys_hid",
            RowIconKind::Controller,
            &hid_title,
            &hid_sub,
            |ui| {
                readout_pill(ui, pal, hid_badge, pal.accent);
            },
        );

        let fan_sub = match &tel.status {
            FanStatus::Connected if !tel.capabilities.supports_manual_boost => format!(
                "{} (Auto-Only) • {} sensors, {} fans",
                tel.capabilities.wmi_interface,
                tel.sensors.len(),
                tel.fans.len(),
            ),
            FanStatus::Connected if !self.fan_config.active => format!(
                "BIOS Automatic (0xA0) via {} • {} sensors, {} fans",
                tel.capabilities.wmi_interface,
                tel.sensors.len(),
                tel.fans.len(),
            ),
            FanStatus::Connected => format!(
                "Custom: {} via {} ({}) • {} sensors, {} fans",
                self.fan_config.active_profile,
                tel.capabilities.wmi_interface,
                tel.capabilities.control_mode.label(),
                tel.sensors.len(),
                tel.fans.len(),
            ),
            FanStatus::Connecting => "Connecting...".to_string(),
            FanStatus::SafetyAutoFallback(_) | FanStatus::Unavailable(_) => {
                "Run as Administrator to unlock fan control.".to_string()
            }
        };
        let mut reset_auto = false;
        icon_setting_row(
            ui,
            pal,
            "sys_wmi",
            RowIconKind::Fan,
            "FAN CONTROL",
            &fan_sub,
            |ui| {
                let is_auto = !self.fan_config.active;
                let lbl = if is_auto { "AUTO ACTIVE" } else { "AUTOMATIC" };
                if bracket_btn(ui, pal, lbl, is_auto).clicked() && self.fan_config.active {
                    reset_auto = true;
                }
            },
        );
        if reset_auto {
            self.fan_config.active = false;
            self.fan_worker.lock().unwrap().reset_to_bios_auto();
            self.sync_fan_and_persist();
            self.notice = Some((
                "Restored BIOS Automatic fan control (0xA0).".to_string(),
                false,
            ));
        }

        ui.add_space(4.0);
        let mut dummy = false;
        self.ui_fan_sensors_section(ui, pal, tel, &mut dummy, false);

        ui.add_space(8.0);
        let arrow = if self.show_advanced_info { "v" } else { ">" };
        if ui
            .add(
                egui::Button::new(
                    egui::RichText::new(format!("{arrow} Advanced Info"))
                        .size(11.5)
                        .color(pal.text_muted),
                )
                .fill(Color32::TRANSPARENT)
                .stroke(Stroke::new(1.0, pal.border)),
            )
            .clicked()
        {
            self.show_advanced_info = !self.show_advanced_info;
        }
        if self.show_advanced_info {
            ui.add_space(6.0);
            let mut pwr_changed = false;
            self.ui_power_mode_row(ui, pal, tel, &mut pwr_changed);
            if pwr_changed {
                self.sync_fan_and_persist();
            }
            card_frame(pal).show(ui, |ui| {
                if let ConnectionStatus::Connected { caps, elc, fw } = conn {
                    let line = format!(
                        "Protocol: {} ({}) | Controller: {} | Firmware: {}",
                        caps.api_version.code(),
                        caps.device_profile,
                        elc.map(|c| format!("0x{:04X} ({} zones)", c.platform_id, c.zone_count))
                            .unwrap_or_else(|| format!("{} zones", caps.max_zones)),
                        fw.map(|(a, b, c)| format!("v{a}.{b}.{c}"))
                            .unwrap_or_else(|| "N/A".to_string())
                    );
                    ui.label(
                        egui::RichText::new(line)
                            .size(10.5)
                            .monospace()
                            .color(pal.text_muted),
                    );
                }
                if !tel.raw_debug.is_empty() {
                    ui.label(
                        egui::RichText::new(&tel.raw_debug)
                            .size(10.5)
                            .monospace()
                            .color(pal.text_dim),
                    );
                }
                for s in &tel.sensors {
                    ui.label(
                        egui::RichText::new(format!(
                            "Sensor {} (0x{:04X}): {} °C",
                            s.sensor_id, s.sensor_id, s.temp_c
                        ))
                        .size(10.5)
                        .monospace()
                        .color(pal.text_dim),
                    );
                }
            });
        }
    }

    fn ui_settings(
        &mut self,
        ui: &mut egui::Ui,
        pal: ThemePalette,
        conn: &ConnectionStatus,
        tel: &FanTelemetry,
    ) {
        ui.add_space(4.0);

        match self.settings_sub {
            SettingsSub::Appearance => {
                draw_micro_header(ui, pal, "APP UI THEME", "INTERFACE VISUAL STYLE");

                for pair in AppTheme::ALL.chunks(2) {
                    ui.columns(2, |cols| {
                        for (i, &theme) in pair.iter().enumerate() {
                            let active = self.app_theme == theme;
                            if draw_theme_swatch_card(&mut cols[i], theme, active) {
                                self.app_theme = theme;
                                configure_style(cols[i].ctx(), theme);
                                apply_glass_backdrop(
                                    self.hwnd,
                                    theme == AppTheme::TransparentGlass,
                                );
                                self.presets.app_theme = theme;
                                let _ = self.presets.save(&self.presets_path);
                            }
                        }
                    });
                    ui.add_space(8.0);
                }

                ui.add_space(4.0);
                draw_micro_header(ui, pal, "FONT & INTERFACE SCALE", "DISPLAY PREFERENCE");
                let mut scale = self.ui_scale;
                let mut scale_changed = false;
                let scale_presets: [(f32, &str); 6] = [
                    (0.85, "85% (Compact)"),
                    (0.95, "95%"),
                    (1.00, "100% (Default)"),
                    (1.10, "110%"),
                    (1.20, "120%"),
                    (1.30, "130% (Large)"),
                ];
                let scale_badge = format!("{:.0}%", scale * 100.0);
                let scale_card = card_frame(pal)
                    .inner_margin(egui::Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new("Font & Interface Scale")
                                    .size(13.5)
                                    .strong()
                                    .color(pal.text_primary),
                            );
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if stepper_pm_btn(ui, pal, scale < 1.30, "+") {
                                        scale = (scale + 0.05).min(1.30);
                                        scale_changed = true;
                                    }
                                    readout_pill(ui, pal, &scale_badge, pal.accent);
                                    if stepper_pm_btn(ui, pal, scale > 0.85, "-") {
                                        scale = (scale - 0.05).max(0.85);
                                        scale_changed = true;
                                    }
                                    egui::ComboBox::from_id_salt("ui_scale_combo")
                                        .width(126.0)
                                        .selected_text(scale_badge.clone())
                                        .show_ui(ui, |ui| {
                                            for &(preset_val, preset_lbl) in &scale_presets {
                                                let sel = (scale - preset_val).abs() < 0.02;
                                                if ui.selectable_label(sel, preset_lbl).clicked() {
                                                    scale = preset_val;
                                                    scale_changed = true;
                                                }
                                            }
                                        });
                                },
                            );
                        });
                        ui.add_space(6.0);
                        let mut norm = ((scale - 0.85) / 0.45).clamp(0.0, 1.0);
                        if orange_track_slider(ui, pal, "ui_scale_slider", &mut norm, false) {
                            let next = ((0.85 + norm * 0.45) * 20.0).round() / 20.0;
                            scale = next.clamp(0.85, 1.30);
                            scale_changed = (scale - self.ui_scale).abs() > f32::EPSILON;
                        }
                    });
                paint_corner_brackets(
                    &ui.painter_at(scale_card.response.rect.expand(2.0)),
                    scale_card.response.rect,
                    6.0,
                    to_color32_raw(pal.accent, 165),
                );
                if scale_changed {
                    self.ui_scale = scale;
                    ui.ctx().set_zoom_factor(scale);
                    self.presets.ui_scale = scale;
                    let _ = self.presets.save(&self.presets_path);
                }
            }
            SettingsSub::Startup => {
                draw_micro_header(ui, pal, "WINDOW BEHAVIOR", "SYSTEM INTEGRATION");
                let mut start = self.start_with_windows;
                let mut start_changed = false;
                setting_row(
                    ui,
                    pal,
                    "set_startup",
                    "LAUNCH AT STARTUP",
                    "Start minimized in the system tray.",
                    |ui| {
                        if toggle_with_status(ui, "set_start_tog", pal, &mut start).changed() {
                            start_changed = true;
                        }
                    },
                );
                if start_changed {
                    match set_startup_enabled(start) {
                        Ok(()) => {
                            self.start_with_windows = start;
                            self.presets.start_with_windows = start;
                            let _ = self.presets.save(&self.presets_path);
                            self.notice = Some((
                                if start {
                                    "Enabled launch at startup.".to_string()
                                } else {
                                    "Disabled launch at startup.".to_string()
                                },
                                false,
                            ));
                        }
                        Err(err) => self.notice = Some((err, true)),
                    }
                }

                let mut min_tray = self.minimize_to_tray;
                setting_row(
                    ui,
                    pal,
                    "set_min_tray",
                    "MINIMIZE TO SYSTEM TRAY ON CLOSE",
                    "When ON, clicking X hides to the system tray. Use tray icon -> Quit to exit completely.",
                    |ui| {
                        if toggle_with_status(ui, "set_min_tray_tog", pal, &mut min_tray).changed()
                        {
                            self.minimize_to_tray = min_tray;
                            self.presets.minimize_to_tray = min_tray;
                            let _ = self.presets.save(&self.presets_path);
                        }
                    },
                );

                let mut launch_min = self.launch_minimized;
                setting_row(
                    ui,
                    pal,
                    "set_launch_min",
                    "LAUNCH MINIMIZED TO SYSTEM TRAY",
                    "Hide the main window into the system tray on startup.",
                    |ui| {
                        if toggle_with_status(ui, "set_launch_min_tog", pal, &mut launch_min)
                            .changed()
                        {
                            self.launch_minimized = launch_min;
                            self.presets.launch_minimized = launch_min;
                            let _ = self.presets.save(&self.presets_path);
                        }
                    },
                );

                ui.add_space(6.0);
                draw_micro_header(ui, pal, "PROFILES", "BACKUP & SHARING");
                let mut do_export = false;
                let mut do_import = false;
                setting_row(
                    ui,
                    pal,
                    "set_profile_io",
                    "Profiles",
                    "Save or load your themes, gradients, and fan curves.",
                    |ui| {
                        ui.horizontal(|ui| {
                            if bracket_btn(ui, pal, "IMPORT", false).clicked() {
                                do_import = true;
                            }
                            if bracket_btn(ui, pal, "EXPORT", false).clicked() {
                                do_export = true;
                            }
                        });
                    },
                );
                if do_export && let Some(dest) = pick_profile_file(true, "aurora-r12-profile.toml")
                {
                    self.presets.app_theme = self.app_theme;
                    self.presets.set_state(&self.config);
                    self.presets.fan = self.fan_config.clone();
                    match self.presets.export_profile(&dest) {
                        Ok(()) => {
                            self.notice =
                                Some((format!("Exported profile to {}", dest.display()), false));
                        }
                        Err(e) => self.notice = Some((e, true)),
                    }
                }
                if do_import && let Some(src) = pick_profile_file(false, "") {
                    match PresetsFile::import_profile(&src) {
                        Ok(mut imported) => {
                            imported.fan.ensure_builtins();
                            let next_rgb = imported.current_config();
                            let next_fan = imported.fan.clone();
                            self.presets = imported;
                            self.app_theme = self.presets.app_theme;
                            self.minimize_to_tray = self.presets.minimize_to_tray;
                            self.launch_minimized = self.presets.launch_minimized;
                            self.hardware_only_sync = self.presets.hardware_only_sync;
                            self.worker.set_hardware_only_sync(self.hardware_only_sync);
                            self.ui_scale = self.presets.ui_scale.clamp(0.85, 1.30);
                            configure_style(ui.ctx(), self.app_theme);
                            ui.ctx().set_zoom_factor(self.ui_scale);
                            apply_glass_backdrop(
                                self.hwnd,
                                self.app_theme == AppTheme::TransparentGlass,
                            );
                            self.config = next_rgb;
                            self.fan_config = next_fan;
                            self.sync_and_persist(PendingUpdate::FullConfig);
                            self.sync_fan_and_persist();
                            self.notice =
                                Some((format!("Imported profile from {}", src.display()), false));
                        }
                        Err(e) => self.notice = Some((e, true)),
                    }
                }
            }
            SettingsSub::Hardware => {
                let conn_caps = conn.connected_caps();
                let nvm_unlocked =
                    conn_caps.is_some_and(|c| c.supports_nvm_save && c.is_verified());
                let pwr_slot_unlocked =
                    conn_caps.is_some_and(|c| c.supports_power_slot_fix && c.is_verified());

                draw_micro_header(ui, pal, "HARDWARE MEMORY", "CONTROLLER & SAFETY");
                let mut req_save_nvm = false;
                let nvm_desc = if nvm_unlocked {
                    "Keep current colors even when the app is closed."
                } else {
                    "Locked: Persistent NVM save (0x0061) requires a verified AW-ELC controller."
                };
                setting_row(ui, pal, "hw_nvm", "Save Lighting to PC", nvm_desc, |ui| {
                    if nvm_unlocked {
                        if bracket_btn(ui, pal, "SAVE TO PC", true).clicked() {
                            req_save_nvm = true;
                        }
                    } else if bracket_btn(ui, pal, "LOCKED", false).clicked() {
                        self.notice = Some((
                                "Locked: Save to PC (0x0061) is disabled on unverified/unsupported hardware."
                                    .to_string(),
                                true,
                            ));
                    }
                });
                if req_save_nvm && nvm_unlocked {
                    self.confirm_nvm_modal = Some(HardwareActionKind::SaveNvm);
                }

                let mut req_fix_pwr = false;
                let fix_desc = if pwr_slot_unlocked {
                    "Resets the side logo if it ever strobes or gets stuck."
                } else {
                    "Locked: Power slot rebind (0x22) is disabled on unverified/unsupported hardware."
                };
                setting_row(ui, pal, "hw_fix_pwr", "Fix Flickering", fix_desc, |ui| {
                    if pwr_slot_unlocked {
                        if bracket_btn(ui, pal, "FIX FLICKERING", false).clicked() {
                            req_fix_pwr = true;
                        }
                    } else if bracket_btn(ui, pal, "LOCKED", false).clicked() {
                        self.notice = Some((
                                "Locked: Fix Flickering (0x22) is disabled on unverified/unsupported hardware."
                                    .to_string(),
                                true,
                            ));
                    }
                });
                if req_fix_pwr && pwr_slot_unlocked {
                    self.worker
                        .trigger_hardware_action(&self.config, HardwareActionKind::FixPowerSlot);
                }

                let mut req_reset_nvm = false;
                let mut req_reset_auto = false;
                setting_row(
                    ui,
                    pal,
                    "hw_reset",
                    "Reset All",
                    "Restore default lighting and automatic fan control.",
                    |ui| {
                        ui.horizontal(|ui| {
                            if bracket_btn(ui, pal, "AUTO FANS", false).clicked() {
                                req_reset_auto = true;
                            }
                            if nvm_unlocked {
                                if bracket_btn(ui, pal, "RESET LIGHTING", false).clicked() {
                                    req_reset_nvm = true;
                                }
                            } else if bracket_btn(ui, pal, "NVM LOCKED", false).clicked() {
                                self.notice = Some((
                                    "Locked: NVM reset (0x0061) requires a verified controller."
                                        .to_string(),
                                    true,
                                ));
                            }
                        });
                    },
                );
                if req_reset_nvm && nvm_unlocked {
                    self.confirm_nvm_modal = Some(HardwareActionKind::ResetNvm);
                }
                if req_reset_auto {
                    self.fan_config.active = false;
                    self.fan_worker.lock().unwrap().reset_to_bios_auto();
                    self.sync_fan_and_persist();
                }

                setting_row(
                    ui,
                    pal,
                    "hw_calibrate",
                    "Calibrate Fans & Max RPM",
                    "Briefly runs fans at 100% to measure max RPM for accurate percentage bars.",
                    |ui| {
                        if bracket_btn(ui, pal, "CALIBRATE HARDWARE", false).clicked() {
                            self.fan_worker.lock().unwrap().calibrate_fans();
                            self.notice = Some((
                                "Calibrating hardware fans (~3 seconds)...".to_string(),
                                false,
                            ));
                        }
                    },
                );

                let mut hw_only = self.hardware_only_sync;
                setting_row(
                    ui,
                    pal,
                    "hw_sync_only",
                    "Hardware-Only Sync Mode",
                    "Disables background USB animation streaming for zero idle USB traffic.",
                    |ui| {
                        if toggle_with_status(ui, "hw_sync_only_tog", pal, &mut hw_only).changed() {
                            self.hardware_only_sync = hw_only;
                            self.config.hardware_only_sync = hw_only;
                            self.worker.set_hardware_only_sync(hw_only);
                            self.sync_and_persist(PendingUpdate::FullConfig);
                            self.notice = Some((
                                if hw_only {
                                    "Hardware-Only Sync Mode enabled (66 FPS native hardware sync, zero USB streaming)."
                                        .to_string()
                                } else {
                                    "Hardware-Only Sync Mode disabled (smooth 10 FPS dirty-zone 0x27 streaming active)."
                                        .to_string()
                                },
                                false,
                            ));
                        }
                    },
                );

                ui.add_space(6.0);
                draw_micro_header(ui, pal, "AWCC SERVICE CONTROL", "CONFLICT PREVENTION");
                let mut disable_awcc = self.awcc_service.disabled;
                let awcc_desc = if !self.awcc_service.installed {
                    "AWCC service is not installed on this system (no conflict detected)."
                        .to_string()
                } else if self.awcc_service.disabled {
                    format!(
                        "{} is disabled to prevent RGB and fan conflicts.",
                        self.awcc_service.service_name
                    )
                } else {
                    format!(
                        "{} is enabled ({}). Disable to avoid lighting flicker.",
                        self.awcc_service.service_name,
                        if self.awcc_service.running {
                            "running"
                        } else {
                            "stopped"
                        }
                    )
                };
                setting_row(
                    ui,
                    pal,
                    "hw_awcc_svc",
                    "DISABLE ALIENWARE COMMAND CENTER SERVICE (AWCC)",
                    &awcc_desc,
                    |ui| {
                        if toggle_with_status(ui, "awcc_svc_tog", pal, &mut disable_awcc).changed()
                        {
                            if !self.awcc_service.installed {
                                self.notice = Some((
                                    "Alienware Command Center Service (AWCC) is not installed on this PC."
                                        .to_string(),
                                    false,
                                ));
                            } else {
                                match set_awcc_service_disabled(disable_awcc) {
                                    Ok(next) => {
                                        self.awcc_service = next;
                                        self.notice = Some((
                                            if disable_awcc {
                                                "Disabled AWCC Windows service.".to_string()
                                            } else {
                                                "Restored AWCC Windows service.".to_string()
                                            },
                                            false,
                                        ));
                                    }
                                    Err(err) => self.notice = Some((err, true)),
                                }
                            }
                        }
                    },
                );

                ui.add_space(6.0);
                draw_micro_header(ui, pal, "SECURITY & DIAGNOSTICS", "AUDIT LOG");
                let transport_str = match conn.connected_caps().map(|c| c.api_version) {
                    Some(ApiVersion::ApiV4) => "APIv4 send_output_report (0 Feature reports)",
                    Some(ApiVersion::ApiV5) => "APIv5 send_feature_report (64-byte)",
                    Some(ApiVersion::ApiV3) => "APIv3 12-byte HID",
                    Some(ApiVersion::ApiV2) => "APIv2 9-byte HID (4-bit)",
                    Some(ApiVersion::ApiV0Acpi) => "APIv0 ACPI/WMI (4-byte)",
                    Some(ApiVersion::Unsupported) => "Unsupported (Writes Locked)",
                    None => "Controller Offline",
                };
                let priv_str = match tel.status {
                    FanStatus::Connected => "Administrator (WMI Unlocked)",
                    FanStatus::Connecting => "Checking Privilege...",
                    FanStatus::SafetyAutoFallback(_) | FanStatus::Unavailable(_) => {
                        "Standard / Limited (Elevate for WMI)"
                    }
                };
                let (diag_status, diag_col) = match conn {
                    ConnectionStatus::Connected { caps, .. } if caps.is_verified() => {
                        ("Healthy (0x00)", STATUS_GREEN)
                    }
                    ConnectionStatus::Connected { .. } => ("Experimental (NVM Locked)", WARN_AMBER),
                    ConnectionStatus::AwccBlocked(_) => ("Paused (Competing App)", WARN_AMBER),
                    ConnectionStatus::SafeHalted(_) => ("Halted Safely (HID Error)", STATUS_RED),
                    ConnectionStatus::Connecting => ("Initializing", pal.accent),
                    ConnectionStatus::Disconnected(_) => ("Controller Offline", STATUS_RED),
                };
                card_frame(pal)
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Transport: {transport_str}  •  Privilege: {priv_str}"
                                    ))
                                    .size(11.5)
                                    .strong()
                                    .color(pal.text_primary),
                                );
                                ui.label(
                                    egui::RichText::new(format!(
                                        "Active Profile Bounds: Sanitized  •  Driver Health: {diag_status}"
                                    ))
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                            });
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                readout_pill(ui, pal, diag_status, diag_col);
                            });
                        });
                    });

                ui.add_space(6.0);
                draw_micro_header(ui, pal, "OPEN SOURCE CREDITS", "REPOSITORY ATTRIBUTION");
                let cred_card = card_frame(pal)
                    .inner_margin(egui::Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.label(
                                    egui::RichText::new("T-Troll/alien-tools")
                                        .size(13.5)
                                        .strong()
                                        .color(pal.text_primary),
                                );
                                ui.label(
                                    egui::RichText::new(
                                        "AW-ELC HID & AWCC WMI hardware protocol reference • MIT License",
                                    )
                                    .size(10.5)
                                    .color(pal.text_muted),
                                );
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if bracket_btn(ui, pal, "VIEW ON GITHUB ↗", false).clicked() {
                                        open_external_url("https://github.com/T-Troll/alien-tools");
                                    }
                                },
                            );
                        });
                    });
                paint_corner_brackets(
                    &ui.painter_at(cred_card.response.rect.expand(2.0)),
                    cred_card.response.rect,
                    6.0,
                    to_color32_raw(pal.accent, 165),
                );
            }
        }
    }
}

fn contrast_on_accent(accent: Color32) -> Color32 {
    let lum = 0.299 * accent.r() as f32 + 0.587 * accent.g() as f32 + 0.114 * accent.b() as f32;
    if lum > 158.0 {
        Color32::from_rgb(10, 10, 14)
    } else {
        Color32::WHITE
    }
}

fn temp_color(temp_c: i32, accent: Color32) -> Color32 {
    if temp_c >= 80 {
        STATUS_RED
    } else if temp_c >= 65 {
        WARN_AMBER
    } else {
        accent
    }
}

fn install_vodka_fonts(ctx: &egui::Context) {
    let mut fonts = egui::FontDefinitions::default();
    let mut loaded_sans = false;
    for candidate in [
        r"C:\Windows\Fonts\segoeui.ttf",
        r"C:\Windows\Fonts\arial.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(candidate) {
            fonts.font_data.insert(
                "vodka_sans".to_string(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            loaded_sans = true;
            break;
        }
    }
    if loaded_sans && let Some(list) = fonts.families.get_mut(&egui::FontFamily::Proportional) {
        list.insert(0, "vodka_sans".to_string());
    }

    let mut display_chain = Vec::new();
    for candidate in [
        r"C:\Windows\Fonts\seguibl.ttf",
        r"C:\Windows\Fonts\segoeuib.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(candidate) {
            fonts.font_data.insert(
                "vodka_display".to_string(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            display_chain.push("vodka_display".to_string());
            break;
        }
    }
    if let Some(prop) = fonts.families.get(&egui::FontFamily::Proportional) {
        display_chain.extend(prop.iter().cloned());
    }
    fonts
        .families
        .insert(egui::FontFamily::Name("display".into()), display_chain);

    let mut italic_chain = Vec::new();
    for candidate in [
        r"C:\Windows\Fonts\seguibli.ttf",
        r"C:\Windows\Fonts\segoeuiz.ttf",
        r"C:\Windows\Fonts\segoeuib.ttf",
    ] {
        if let Ok(bytes) = std::fs::read(candidate) {
            fonts.font_data.insert(
                "vodka_display_italic".to_string(),
                std::sync::Arc::new(egui::FontData::from_owned(bytes)),
            );
            italic_chain.push("vodka_display_italic".to_string());
            break;
        }
    }
    if let Some(prop) = fonts.families.get(&egui::FontFamily::Proportional) {
        italic_chain.extend(prop.iter().cloned());
    }
    fonts.families.insert(
        egui::FontFamily::Name("display_italic".into()),
        italic_chain,
    );

    if let Ok(bytes) = std::fs::read(r"C:\Windows\Fonts\CascadiaMono.ttf") {
        fonts.font_data.insert(
            "vodka_mono".to_string(),
            std::sync::Arc::new(egui::FontData::from_owned(bytes)),
        );
        if let Some(list) = fonts.families.get_mut(&egui::FontFamily::Monospace) {
            list.insert(0, "vodka_mono".to_string());
        }
    }
    ctx.set_fonts(fonts);
}

fn paint_ambient_canvas_glow(p: &egui::Painter, rect: Rect, pal: ThemePalette) {
    let center = Pos2::new(
        rect.left() + rect.width() * 0.24,
        rect.top() + rect.height() * 0.16,
    );
    let r = rect.width().max(rect.height()) * 0.52;
    p.circle_filled(center, r, to_color32_raw(pal.accent, 6));
    p.circle_filled(center, r * 0.65, to_color32_raw(pal.accent, 9));
    p.circle_filled(
        Pos2::new(rect.right() - rect.width() * 0.18, rect.bottom() * 0.84),
        r * 0.55,
        Color32::from_rgba_unmultiplied(100, 116, 139, 10),
    );
}

fn paint_corner_brackets(p: &egui::Painter, rect: Rect, len: f32, col: Color32) {
    let stroke = Stroke::new(1.2, col);
    let tl = rect.left_top();
    let tr = rect.right_top();
    let bl = rect.left_bottom();
    let br = rect.right_bottom();
    for seg in [
        [tl, Pos2::new(tl.x + len, tl.y)],
        [tl, Pos2::new(tl.x, tl.y + len)],
        [tr, Pos2::new(tr.x - len, tr.y)],
        [tr, Pos2::new(tr.x, tr.y + len)],
        [bl, Pos2::new(bl.x + len, bl.y)],
        [bl, Pos2::new(bl.x, bl.y - len)],
        [br, Pos2::new(br.x - len, br.y)],
        [br, Pos2::new(br.x, br.y - len)],
    ] {
        p.line_segment(seg, stroke);
    }
}

#[derive(Clone, Copy)]
enum RowIconKind {
    Controller,
    Fan,
    Temp,
    Gpu,
}

fn draw_row_icon(p: &egui::Painter, rect: Rect, kind: RowIconKind, col: Color32) {
    let c = rect.center();
    let s = Stroke::new(1.3, col);
    match kind {
        RowIconKind::Controller => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::new(11.0, 8.0)),
                CornerRadius::same(2),
                s,
                StrokeKind::Inside,
            );
            p.circle_filled(Pos2::new(c.x - 2.5, c.y), 1.3, col);
            p.circle_filled(Pos2::new(c.x + 2.5, c.y), 1.3, col);
        }
        RowIconKind::Fan => {
            p.circle_stroke(c, 5.5, s);
            p.circle_filled(c, 1.5, col);
            p.line_segment([Pos2::new(c.x, c.y - 4.5), Pos2::new(c.x, c.y + 4.5)], s);
            p.line_segment([Pos2::new(c.x - 4.5, c.y), Pos2::new(c.x + 4.5, c.y)], s);
        }
        RowIconKind::Temp => {
            p.line_segment(
                [Pos2::new(c.x, c.y - 5.0), Pos2::new(c.x, c.y + 2.5)],
                Stroke::new(2.0, col),
            );
            p.circle_filled(Pos2::new(c.x, c.y + 3.5), 2.8, col);
        }
        RowIconKind::Gpu => {
            p.rect_stroke(
                Rect::from_center_size(c, Vec2::new(12.0, 8.0)),
                CornerRadius::same(1),
                s,
                StrokeKind::Inside,
            );
            p.circle_stroke(Pos2::new(c.x - 2.2, c.y), 2.0, Stroke::new(1.1, col));
            p.circle_stroke(Pos2::new(c.x + 2.5, c.y), 2.0, Stroke::new(1.1, col));
        }
    }
}

fn draw_micro_header(ui: &mut egui::Ui, pal: ThemePalette, left: &str, right_desc: &str) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(10.0), egui::Sense::hover());
        let ip = ui.painter_at(icon_rect);
        let c = icon_rect.center();
        ip.add(egui::Shape::convex_polygon(
            vec![
                Pos2::new(c.x, c.y - 3.6),
                Pos2::new(c.x + 3.6, c.y),
                Pos2::new(c.x, c.y + 3.6),
                Pos2::new(c.x - 3.6, c.y),
            ],
            pal.accent,
            Stroke::NONE,
        ));
        ui.label(
            egui::RichText::new(left)
                .size(10.0)
                .monospace()
                .strong()
                .color(pal.text_muted),
        );
        if !right_desc.is_empty() {
            ui.label(
                egui::RichText::new(format!("// {right_desc}"))
                    .size(10.0)
                    .monospace()
                    .color(pal.text_dim),
            );
        }
    });
    ui.add_space(3.0);
}

fn bracket_btn(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    label: &str,
    accented: bool,
) -> egui::Response {
    let text = format!("[ {label} ]");
    let font = egui::FontId::monospace(10.5);
    let tw = ui
        .painter()
        .layout_no_wrap(text.clone(), font.clone(), pal.text_primary)
        .size()
        .x;
    let (rect, resp) =
        ui.allocate_exact_size(Vec2::new((tw + 14.0).ceil(), 24.0), egui::Sense::click());
    let hov = ui.ctx().animate_bool_with_time_and_easing(
        resp.id.with("brk_hov"),
        resp.hovered(),
        0.14,
        easing::cubic_out,
    );
    let p = ui.painter_at(rect);
    let fill = if accented {
        pal.accent.lerp_to_gamma(pal.accent_hover, hov * 0.5)
    } else {
        pal.surface.lerp_to_gamma(pal.surface_hover, hov)
    };
    let border = if accented {
        pal.accent
    } else {
        pal.border.lerp_to_gamma(pal.accent, hov)
    };
    let fg = if accented {
        pal.accent_fg
    } else {
        pal.text_muted.lerp_to_gamma(pal.accent, hov)
    };
    p.rect_filled(rect, CornerRadius::same(5), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
    p.text(rect.center(), egui::Align2::CENTER_CENTER, text, font, fg);
    resp
}

fn readout_pill(ui: &mut egui::Ui, pal: ThemePalette, text: &str, col: Color32) {
    egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, to_color32_raw(col, 175)))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(egui::Margin::symmetric(8, 3))
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(text)
                    .size(11.5)
                    .monospace()
                    .strong()
                    .color(col),
            );
        });
}

fn icon_setting_row(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    icon: RowIconKind,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let row_id = ui.scope_id().with(id_salt);
    let hover_t = ui.ctx().animate_bool_with_time_and_easing(
        row_id.with("bg"),
        ui.rect_contains_pointer(
            ui.available_rect_before_wrap()
                .with_max_y(ui.cursor().top() + 45.0),
        ),
        0.15,
        easing::cubic_out,
    );
    let frame_resp = egui::Frame::new()
        .fill(pal.card.lerp_to_gamma(pal.surface, hover_t * 0.7))
        .stroke(Stroke::new(
            1.0,
            pal.border.lerp_to_gamma(pal.border_hover, hover_t * 0.85),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(
            12,
            if desc.is_empty() { 8 } else { 6 },
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (irect, _) = ui.allocate_exact_size(Vec2::splat(16.0), egui::Sense::hover());
                draw_row_icon(&ui.painter_at(irect), irect, icon, pal.accent);
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(title)
                            .size(13.0)
                            .strong()
                            .color(pal.text_primary),
                    );
                    if !desc.is_empty() {
                        ui.label(egui::RichText::new(desc).size(10.5).color(pal.text_muted));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    control(ui);
                });
            });
        });
    ui.add_space(4.0);
    frame_resp.response
}

fn full_width_slanted_bar(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_prefix: &str,
    labels: &[&str],
    selected: &mut usize,
) -> bool {
    if labels.is_empty() {
        return false;
    }
    let mut changed = false;
    let count = labels.len();
    let avail = ui.available_width().max(120.0);
    let inner_w = (avail - 8.0).max(80.0);
    let gap = 6.0;
    let item_w = ((inner_w - gap * (count as f32 - 1.0)) / count as f32).max(40.0);
    let font = display_font(11.5);
    let pill_radius = CornerRadius::same(7);

    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(4.0)
        .show(ui, |ui| {
            ui.set_width(inner_w);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (idx, &lbl) in labels.iter().enumerate() {
                    let active = *selected == idx;
                    let pid = ui.scope_id().with((id_prefix, idx));
                    let anim = ui.ctx().animate_bool_with_time_and_easing(
                        pid,
                        active,
                        ANIM_SPEED,
                        easing::cubic_out,
                    );
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(item_w, 28.0), egui::Sense::click());
                    let hov = ui.ctx().animate_bool_with_time_and_easing(
                        pid.with("hov"),
                        resp.hovered(),
                        0.14,
                        easing::cubic_out,
                    );
                    let p = ui.painter_at(rect.expand(4.0));
                    if active && anim > 0.85 {
                        paint_slab_pill(&p, rect, pill_radius, pal, hov);
                    } else {
                        let fill = pal
                            .surface
                            .lerp_to_gamma(pal.surface_hover, hov)
                            .lerp_to_gamma(pal.accent, anim);
                        p.rect_filled(rect, pill_radius, fill);
                        p.rect_stroke(
                            rect,
                            pill_radius,
                            Stroke::new(1.0, pal.border.lerp_to_gamma(pal.accent, hov * 0.75)),
                            StrokeKind::Inside,
                        );
                    }
                    let tc = pal
                        .text_muted
                        .lerp_to_gamma(pal.text_primary, hov)
                        .lerp_to_gamma(pal.accent_fg, anim);
                    p.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        lbl,
                        font.clone(),
                        tc,
                    );
                    if resp.clicked() && *selected != idx {
                        *selected = idx;
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn stepper_pm_btn(ui: &mut egui::Ui, pal: ThemePalette, enabled: bool, sym: &str) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(22.0), egui::Sense::click());
    let p = ui.painter_at(rect);
    p.rect_filled(
        rect,
        CornerRadius::same(5),
        if enabled && resp.hovered() {
            pal.surface_hover
        } else {
            pal.surface
        },
    );
    p.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(
            1.0,
            if enabled && resp.hovered() {
                pal.accent
            } else {
                pal.border
            },
        ),
        StrokeKind::Inside,
    );
    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        sym,
        egui::FontId::monospace(12.5),
        if enabled { pal.accent } else { pal.text_dim },
    );
    enabled && resp.clicked()
}

fn paint_slab_pill(
    p: &egui::Painter,
    rect: Rect,
    radius: CornerRadius,
    pal: ThemePalette,
    hover_t: f32,
) {
    let top_col = pal.accent_top.lerp_to_gamma(Color32::WHITE, hover_t * 0.14);
    let bot_col = pal.accent.lerp_to_gamma(pal.accent_hover, hover_t);
    p.rect_filled(rect, radius, bot_col);
    let top_half = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.center().y));
    p.with_clip_rect(top_half)
        .rect_filled(rect, radius, bot_col.lerp_to_gamma(top_col, 0.55));
    p.rect_stroke(
        rect,
        radius,
        Stroke::new(1.0, top_col.lerp_to_gamma(bot_col, 0.4)),
        StrokeKind::Inside,
    );
}

fn draw_brand_mark(ui: &mut egui::Ui, pal: ThemePalette, brand_icon: Option<&egui::TextureHandle>) {
    ui.horizontal(|ui| {
        if let Some(tex) = brand_icon {
            ui.add(
                egui::Image::new(egui::load::SizedTexture::new(tex.id(), Vec2::splat(26.0)))
                    .corner_radius(CornerRadius::same(5)),
            );
        } else {
            let (rect, _) = ui.allocate_exact_size(Vec2::splat(26.0), egui::Sense::hover());
            let p = ui.painter_at(rect);
            let c = rect.center();
            let hex: Vec<Pos2> = (0..6)
                .map(|i| {
                    let a = std::f32::consts::FRAC_PI_6 + i as f32 * std::f32::consts::FRAC_PI_3;
                    Pos2::new(c.x + 11.0 * a.cos(), c.y + 11.0 * a.sin())
                })
                .collect();
            p.add(egui::Shape::convex_polygon(
                hex,
                pal.accent_bg,
                Stroke::new(1.6, pal.accent),
            ));
            p.circle_filled(Pos2::new(c.x - 3.2, c.y - 1.0), 1.8, pal.accent);
            p.circle_filled(Pos2::new(c.x + 3.2, c.y - 1.0), 1.8, pal.accent);
        }
        ui.add_space(4.0);
        ui.label(
            egui::RichText::new("AlienRGB Rust")
                .font(display_italic_font(18.0))
                .color(pal.text_primary),
        );
    });
}

fn draw_sub_tab_bar(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_prefix: &str,
    labels: &[&str],
    active_idx: usize,
) -> Option<usize> {
    if labels.is_empty() {
        return None;
    }
    let mut clicked = None;
    let font = egui::FontId::proportional(13.5);
    let gap = 22.0;
    let mut widths = Vec::with_capacity(labels.len());
    let mut total_w = 0.0f32;
    for (i, &lbl) in labels.iter().enumerate() {
        let tw = ui
            .painter()
            .layout_no_wrap(lbl.to_string(), font.clone(), pal.text_primary)
            .size()
            .x;
        let w = (tw + 4.0).ceil();
        widths.push(w);
        if i > 0 {
            total_w += gap;
        }
        total_w += w;
    }
    let (row_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, 24.0), egui::Sense::hover());
    let mut rects = Vec::with_capacity(labels.len());
    let mut cur_x = row_rect.left();
    for &w in &widths {
        rects.push(Rect::from_min_size(
            Pos2::new(cur_x, row_rect.top()),
            Vec2::new(w, 24.0),
        ));
        cur_x += w + gap;
    }
    let target = rects[active_idx.min(rects.len() - 1)];
    let ul_x = ui.ctx().animate_value_with_time(
        ui.scope_id().with((id_prefix, "ul_x")),
        target.left(),
        0.24,
    );
    let ul_w = ui.ctx().animate_value_with_time(
        ui.scope_id().with((id_prefix, "ul_w")),
        target.width(),
        0.24,
    );
    let p = ui.painter_at(row_rect.expand(4.0));
    for (idx, &lbl) in labels.iter().enumerate() {
        let rect = rects[idx];
        let resp = ui.interact(
            rect,
            ui.scope_id().with((id_prefix, "item", idx)),
            egui::Sense::click(),
        );
        let active = idx == active_idx;
        let hov = ui.ctx().animate_bool_with_time_and_easing(
            ui.scope_id().with((id_prefix, "hov", idx)),
            resp.hovered(),
            0.14,
            easing::cubic_out,
        );
        let act_t = ui.ctx().animate_bool_with_time_and_easing(
            ui.scope_id().with((id_prefix, "act", idx)),
            active,
            ANIM_SPEED,
            easing::cubic_out,
        );
        let col = pal
            .text_muted
            .lerp_to_gamma(pal.text_primary, (hov * 0.8 + act_t).min(1.0));
        p.text(
            Pos2::new(rect.center().x, rect.center().y - 1.0),
            egui::Align2::CENTER_CENTER,
            lbl,
            font.clone(),
            col,
        );
        if resp.clicked() && !active {
            clicked = Some(idx);
        }
    }
    let ul_rect = Rect::from_min_max(
        Pos2::new(ul_x, row_rect.bottom() - 2.0),
        Pos2::new(ul_x + ul_w, row_rect.bottom() + 1.0),
    );
    p.rect_filled(ul_rect, CornerRadius::same(2), pal.accent);
    clicked
}

fn paint_card_watermark(p: &egui::Painter, rect: Rect, pal: ThemePalette, seed: usize) {
    let wp = p.with_clip_rect(rect);
    let line_col = to_color32_raw(pal.text_primary, 13);
    let accent_col = to_color32_raw(pal.accent, 20);
    let rx = rect.right() - 26.0;
    let cy = rect.center().y;
    for i in 0..3 {
        let offset = (i as f32) * 11.0 + ((seed % 2) as f32 * 3.0);
        wp.line_segment(
            [
                Pos2::new(rx - 20.0 + offset, rect.bottom() + 4.0),
                Pos2::new(rx + 6.0 + offset, rect.top() - 4.0),
            ],
            Stroke::new(3.0, if i == 1 { accent_col } else { line_col }),
        );
    }
    let dia = vec![
        Pos2::new(rx + 8.0, cy - 11.0),
        Pos2::new(rx + 18.0, cy),
        Pos2::new(rx + 8.0, cy + 11.0),
        Pos2::new(rx - 2.0, cy),
    ];
    wp.add(egui::Shape::closed_line(dia, Stroke::new(1.2, line_col)));
}

fn segmented_preset_strip(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_prefix: &str,
    items: &[(&str, &str, bool)],
) -> Option<usize> {
    if items.is_empty() {
        return None;
    }
    let mut clicked = None;
    let gap = 8.0;
    let count = items.len();
    let avail = ui.available_width();
    let card_w = ((avail - gap * (count as f32 - 1.0)) / count as f32).max(80.0);

    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = gap;
        for (idx, (title, sub, active)) in items.iter().enumerate() {
            let anim = ui.ctx().animate_bool_with_time_and_easing(
                ui.scope_id().with((id_prefix, idx)),
                *active,
                ANIM_SPEED,
                easing::cubic_out,
            );
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(card_w, 58.0), egui::Sense::click());
            let hov = ui.ctx().animate_bool_with_time_and_easing(
                ui.scope_id().with((id_prefix, "hov", idx)),
                resp.hovered(),
                0.15,
                easing::cubic_out,
            );
            let p = ui.painter_at(rect.expand(4.0));
            if *active && anim > 0.9 {
                p.rect_filled(
                    rect.expand(2.5),
                    CornerRadius::same(11),
                    to_color32_raw(pal.accent, 34),
                );
                paint_slab_pill(&p, rect, CornerRadius::same(9), pal, hov);
            } else {
                let bg = pal
                    .surface
                    .lerp_to_gamma(pal.surface_hover, hov)
                    .lerp_to_gamma(pal.accent, anim);
                let border = pal
                    .border
                    .lerp_to_gamma(pal.accent, hov * 0.75)
                    .lerp_to_gamma(pal.accent, anim);
                p.rect_filled(rect, CornerRadius::same(9), bg);
                if card_w >= 135.0 {
                    paint_card_watermark(&p, rect, pal, idx);
                }
                p.rect_stroke(
                    rect,
                    CornerRadius::same(9),
                    Stroke::new(1.0, border),
                    StrokeKind::Inside,
                );
            }
            if *active {
                paint_corner_brackets(
                    &p,
                    rect.shrink(3.5),
                    4.5,
                    to_color32_raw(pal.accent_fg, 145),
                );
            }
            let title_col = pal.text_primary.lerp_to_gamma(pal.accent_fg, anim);
            let sub_col = pal
                .text_muted
                .lerp_to_gamma(to_color32_raw(pal.accent_fg, 195), anim);
            let inner_pad = 9.0;
            let wrap_w = (rect.width() - inner_pad * 2.0).max(40.0);
            let mut title_job = egui::text::LayoutJob::simple(
                (*title).to_string(),
                display_font(12.0),
                title_col,
                wrap_w,
            );
            title_job.halign = egui::Align::Center;
            let title_galley = ui.painter().layout_job(title_job);
            let title_h = title_galley.size().y;
            let title_y = if title_h > 18.0 {
                rect.top() + 8.0
            } else {
                rect.top() + 13.0
            };
            let clipped = p.with_clip_rect(rect.shrink2(Vec2::new(inner_pad, 4.0)));
            clipped.galley(Pos2::new(rect.center().x, title_y), title_galley, title_col);
            clipped.text(
                Pos2::new(rect.center().x, rect.bottom() - 10.5),
                egui::Align2::CENTER_CENTER,
                sub,
                egui::FontId::proportional(10.0),
                sub_col,
            );
            if resp.clicked() {
                clicked = Some(idx);
            }
        }
    });
    clicked
}

fn setting_row(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    title: &str,
    desc: &str,
    control: impl FnOnce(&mut egui::Ui),
) -> egui::Response {
    let row_id = ui.scope_id().with(id_salt);
    let hover_t = ui.ctx().animate_bool_with_time_and_easing(
        row_id.with("bg"),
        ui.rect_contains_pointer(
            ui.available_rect_before_wrap()
                .with_max_y(ui.cursor().top() + 45.0),
        ),
        0.15,
        easing::cubic_out,
    );

    let frame_resp = egui::Frame::new()
        .fill(pal.card.lerp_to_gamma(pal.surface, hover_t * 0.7))
        .stroke(Stroke::new(
            1.0,
            pal.border.lerp_to_gamma(pal.border_hover, hover_t * 0.85),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(
            12,
            if desc.is_empty() { 8 } else { 6 },
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.label(
                        egui::RichText::new(title)
                            .size(13.5)
                            .strong()
                            .color(pal.text_primary),
                    );
                    if !desc.is_empty() {
                        ui.label(egui::RichText::new(desc).size(10.5).color(pal.text_muted));
                    }
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    control(ui);
                });
            });
        });

    ui.add_space(4.0);
    frame_resp.response
}

fn orange_track_slider(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    norm: &mut f32,
    show_ticks: bool,
) -> bool {
    let mut changed = false;
    let avail_w = ui.available_width().max(120.0);
    let h = if show_ticks { 26.0 } else { 20.0 };
    let (rect, sresp) =
        ui.allocate_exact_size(Vec2::new(avail_w, h), egui::Sense::click_and_drag());
    let usable_l = rect.left() + 8.0;
    let usable_r = rect.right() - 8.0;
    let usable_w = (usable_r - usable_l).max(1.0);
    if (sresp.clicked() || sresp.dragged())
        && let Some(pos) = sresp.interact_pointer_pos()
    {
        let next = ((pos.x - usable_l) / usable_w).clamp(0.0, 1.0);
        if (next - *norm).abs() > f32::EPSILON {
            *norm = next;
            changed = true;
        }
    }
    let hov = ui.ctx().animate_bool_with_time_and_easing(
        ui.scope_id().with(id_salt),
        sresp.hovered() || sresp.dragged(),
        0.14,
        easing::cubic_out,
    );
    let p = ui.painter_at(rect.expand(4.0));
    let track_y = rect.top() + 9.0;
    let track_rect = Rect::from_min_max(
        Pos2::new(usable_l, track_y - 3.0),
        Pos2::new(usable_r, track_y + 3.0),
    );
    p.rect_filled(track_rect, CornerRadius::same(3), pal.border_hover);
    let thumb_x = usable_l + (*norm).clamp(0.0, 1.0) * usable_w;
    if thumb_x > usable_l + 0.5 {
        let fill_rect = Rect::from_min_max(track_rect.min, Pos2::new(thumb_x, track_rect.max.y));
        p.rect_filled(
            fill_rect,
            CornerRadius::same(3),
            pal.accent.lerp_to_gamma(pal.accent_hover, hov * 0.4),
        );
    }
    if show_ticks {
        for i in 0..=4 {
            let tx = usable_l + (i as f32 / 4.0) * usable_w;
            p.line_segment(
                [Pos2::new(tx, track_y + 7.5), Pos2::new(tx, track_y + 12.0)],
                Stroke::new(1.0, pal.border_hover),
            );
        }
    }
    let thumb_c = Pos2::new(thumb_x, track_y);
    let thumb_r = 7.5 + hov * 1.0;
    p.circle_filled(thumb_c, thumb_r + 2.5, pal.bg);
    p.circle_filled(thumb_c, thumb_r, Color32::WHITE);
    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_slider_card(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt + Copy,
    title: &str,
    badge_text: &str,
    norm: &mut f32,
    solid_badge: bool,
    show_ticks: bool,
) -> bool {
    let mut changed = false;
    let card_id = ui.scope_id().with(id_salt);
    let hover_t = ui.ctx().animate_bool_with_time_and_easing(
        card_id.with("bg"),
        ui.rect_contains_pointer(
            ui.available_rect_before_wrap()
                .with_max_y(ui.cursor().top() + 72.0),
        ),
        0.15,
        easing::cubic_out,
    );
    egui::Frame::new()
        .fill(pal.card.lerp_to_gamma(pal.surface, hover_t * 0.7))
        .stroke(Stroke::new(
            1.0,
            pal.border.lerp_to_gamma(pal.border_hover, hover_t * 0.85),
        ))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(egui::Margin::symmetric(12, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(title)
                        .size(13.5)
                        .strong()
                        .color(pal.text_primary),
                );
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if solid_badge {
                        let (badge_rect, _) =
                            ui.allocate_exact_size(Vec2::new(74.0, 22.0), egui::Sense::hover());
                        let bp = ui.painter_at(badge_rect);
                        paint_slab_pill(&bp, badge_rect, CornerRadius::same(11), pal, 0.0);
                        bp.text(
                            badge_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            badge_text,
                            egui::FontId::monospace(11.0),
                            pal.accent_fg,
                        );
                    } else {
                        readout_pill(ui, pal, badge_text, pal.accent);
                    }
                });
            });
            ui.add_space(4.0);
            if orange_track_slider(ui, pal, (id_salt, "tr"), norm, show_ticks) {
                changed = true;
            }
        });
    ui.add_space(3.0);
    changed
}

fn draw_brightness_card(ui: &mut egui::Ui, pal: ThemePalette, bright: &mut u8) -> bool {
    let mut norm = (*bright as f32 / 100.0).clamp(0.0, 1.0);
    let badge = format!("{bright}% BRT");
    if draw_slider_card(
        ui,
        pal,
        "brightness_card",
        "Brightness",
        &badge,
        &mut norm,
        true,
        true,
    ) {
        let next_val = (norm * 100.0).round() as u8;
        if next_val != *bright {
            *bright = next_val;
            return true;
        }
    }
    false
}

fn animated_toggle(
    ui: &mut egui::Ui,
    id_salt: impl egui::AsIdSalt,
    pal: ThemePalette,
    on: &mut bool,
) -> egui::Response {
    let desired = Vec2::new(46.0, 26.0);
    let (rect, mut resp) = ui.allocate_exact_size(desired, egui::Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    let t = ui.ctx().animate_bool_with_time_and_easing(
        ui.scope_id().with(id_salt),
        *on,
        ANIM_SPEED,
        easing::cubic_out,
    );
    let track_bg = pal.border_hover.lerp_to_gamma(pal.accent, t);
    let p = ui.painter_at(rect);
    p.rect_filled(rect, CornerRadius::same(13), track_bg);
    let thumb_x = egui::lerp((rect.left() + 13.0)..=(rect.right() - 13.0), t);
    p.circle_filled(Pos2::new(thumb_x, rect.center().y), 10.0, Color32::WHITE);
    resp
}

fn toggle_with_status(
    ui: &mut egui::Ui,
    id_salt: impl egui::AsIdSalt,
    pal: ThemePalette,
    on: &mut bool,
) -> egui::Response {
    // setting_row uses right_to_left: adding switch first places it on the far right,
    // followed by the status tag cleanly to its left.
    let resp = animated_toggle(ui, id_salt, pal, on);
    ui.add_space(8.0);
    ui.label(
        egui::RichText::new(if *on { "[ ON ]" } else { "[ OFF ]" })
            .size(10.5)
            .monospace()
            .strong()
            .color(if *on { pal.accent } else { pal.text_dim }),
    );
    resp
}

fn stepper_arrow_btn(ui: &mut egui::Ui, pal: ThemePalette, enabled: bool, is_right: bool) -> bool {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(24.0), egui::Sense::click());
    let p = ui.painter_at(rect);
    let fill = if enabled && resp.hovered() {
        pal.surface_hover
    } else {
        pal.surface
    };
    p.rect_filled(rect, CornerRadius::same(6), fill);
    p.rect_stroke(
        rect,
        CornerRadius::same(6),
        Stroke::new(
            1.0,
            if enabled {
                if resp.hovered() {
                    pal.accent
                } else {
                    to_color32_raw(pal.accent, 130)
                }
            } else {
                pal.border
            },
        ),
        StrokeKind::Inside,
    );
    let c = rect.center();
    let dir = if is_right { 1.0 } else { -1.0 };
    let tri = vec![
        Pos2::new(c.x - 3.0 * dir, c.y - 4.0),
        Pos2::new(c.x + 3.5 * dir, c.y),
        Pos2::new(c.x - 3.0 * dir, c.y + 4.0),
    ];
    p.add(egui::Shape::convex_polygon(
        tri,
        if enabled { pal.accent } else { pal.text_dim },
        Stroke::NONE,
    ));
    enabled && resp.clicked()
}

fn arrow_stepper(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    val: &mut u8,
    min: u8,
    max: u8,
    step: u8,
    suffix: &str,
) -> bool {
    let mut changed = false;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 5.0;
        if stepper_arrow_btn(ui, pal, *val > min, false) {
            *val = val.saturating_sub(step).max(min);
            changed = true;
        }
        egui::Frame::new()
            .fill(pal.surface)
            .stroke(Stroke::new(1.0, pal.border))
            .corner_radius(CornerRadius::same(6))
            .inner_margin(egui::Margin::symmetric(10, 4))
            .show(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!("{val}{suffix}"))
                        .size(12.0)
                        .monospace()
                        .strong()
                        .color(pal.text_primary),
                );
            });
        if stepper_arrow_btn(ui, pal, *val < max, true) {
            *val = val.saturating_add(step).min(max);
            changed = true;
        }
    });
    changed
}

fn clean_sensor_title(sensor_id: u32, raw_name: &str) -> String {
    match sensor_id {
        257 => "CPU".to_string(),
        258 => "CPU Core".to_string(),
        259 => "Ambient".to_string(),
        260 => "Memory".to_string(),
        261 => "VRM".to_string(),
        262 => "Chassis".to_string(),
        SENSOR_ID_NVIDIA_GPU => {
            let trimmed = raw_name
                .trim()
                .strip_suffix("(NVML)")
                .unwrap_or(raw_name)
                .trim();
            if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("NVIDIA GPU") {
                "GPU".to_string()
            } else {
                trimmed.to_string()
            }
        }
        _ => raw_name.to_string(),
    }
}

fn clean_fan_title(fan_index: usize, raw_name: &str) -> String {
    match fan_index {
        0 => "Top Fan".to_string(),
        1 => "Front Fan".to_string(),
        _ => raw_name.to_string(),
    }
}

fn short_sensor_pill(sensor_id: u32, _full_label: &str) -> String {
    match sensor_id {
        257 => "CPU".to_string(),
        258 => "Core".to_string(),
        259 => "Ambient".to_string(),
        260 => "Memory".to_string(),
        261 => "VRM".to_string(),
        262 => "Chassis".to_string(),
        SENSOR_ID_NVIDIA_GPU => "GPU".to_string(),
        other => format!("Sensor {other}"),
    }
}

fn segmented_pills(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_prefix: &str,
    labels: &[&str],
    selected: &mut usize,
) -> bool {
    if labels.is_empty() {
        return false;
    }
    let mut changed = false;
    let font = egui::FontId::proportional(11.0);
    let spacing_x = 4.0;
    let h_pad = 13.0;
    let mut pill_widths = Vec::with_capacity(labels.len());
    let mut total_w = 0.0f32;
    for (i, &lbl) in labels.iter().enumerate() {
        let tw = ui
            .painter()
            .layout_no_wrap(lbl.to_string(), font.clone(), pal.text_primary)
            .size()
            .x;
        let pw = (tw + h_pad).ceil();
        pill_widths.push(pw);
        if i > 0 {
            total_w += spacing_x;
        }
        total_w += pw;
    }
    let avail = ui.available_width().max(80.0);
    let needed_w = total_w.min(avail);
    let mut row_count = 1.0f32;
    let mut line_w = 0.0f32;
    for &pw in &pill_widths {
        let next = if line_w == 0.0 {
            pw
        } else {
            line_w + spacing_x + pw
        };
        if next > avail + 0.5 && line_w > 0.0 {
            row_count += 1.0;
            line_w = pw;
        } else {
            line_w = next;
        }
    }
    let alloc_w = needed_w + 6.0;
    let alloc_h = row_count * 26.0 + (row_count - 1.0) * 3.0 + 6.0;

    egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(8))
        .inner_margin(3.0)
        .show(ui, |ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(alloc_w - 6.0, alloc_h - 6.0),
                egui::Layout::left_to_right(egui::Align::Center).with_main_wrap(true),
                |ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(spacing_x, 3.0);
                    for (idx, &lbl) in labels.iter().enumerate() {
                        let active = *selected == idx;
                        let pill_id = ui.scope_id().with((id_prefix, idx));
                        let anim = ui.ctx().animate_bool_with_time_and_easing(
                            pill_id,
                            active,
                            ANIM_SPEED,
                            easing::cubic_out,
                        );
                        let (rect, resp) = ui.allocate_exact_size(
                            Vec2::new(pill_widths[idx], 26.0),
                            egui::Sense::click(),
                        );
                        let hov = ui.ctx().animate_bool_with_time_and_easing(
                            pill_id.with("hov"),
                            resp.hovered(),
                            0.14,
                            easing::cubic_out,
                        );
                        let p = ui.painter_at(rect);
                        if active && anim > 0.9 {
                            paint_slab_pill(&p, rect, CornerRadius::same(6), pal, hov);
                        } else {
                            let inactive_fill =
                                Color32::TRANSPARENT.lerp_to_gamma(pal.surface_hover, hov);
                            let fill = inactive_fill.lerp_to_gamma(pal.accent, anim);
                            p.rect_filled(rect, CornerRadius::same(6), fill);
                        }
                        let text_col = pal
                            .text_muted
                            .lerp_to_gamma(pal.text_primary, hov)
                            .lerp_to_gamma(pal.accent_fg, anim);
                        p.text(
                            rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lbl,
                            font.clone(),
                            text_col,
                        );
                        if resp.clicked() && *selected != idx {
                            *selected = idx;
                            changed = true;
                        }
                        if idx + 1 < labels.len() && !active && *selected != idx + 1 {
                            let dx = rect.right() + spacing_x * 0.5;
                            p.line_segment(
                                [
                                    Pos2::new(dx, rect.top() + 5.0),
                                    Pos2::new(dx, rect.bottom() - 5.0),
                                ],
                                Stroke::new(1.0, to_color32_raw(pal.border, 180)),
                            );
                        }
                    }
                },
            );
        });
    changed
}

fn vodka_slider_unit(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    norm: &mut f32,
    readout: &str,
) -> bool {
    let mut changed = false;
    ui.allocate_ui_with_layout(
        Vec2::new(208.0, 24.0),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let track_w = 152.0;
            let (rect, resp) =
                ui.allocate_exact_size(Vec2::new(track_w, 24.0), egui::Sense::click_and_drag());
            let usable_l = rect.left() + 9.0;
            let usable_r = rect.right() - 9.0;
            let usable_w = (usable_r - usable_l).max(1.0);
            if (resp.clicked() || resp.dragged())
                && let Some(pos) = resp.interact_pointer_pos()
            {
                let next = ((pos.x - usable_l) / usable_w).clamp(0.0, 1.0);
                if (next - *norm).abs() > f32::EPSILON {
                    *norm = next;
                    changed = true;
                }
            }
            let hov = ui.ctx().animate_bool_with_time_and_easing(
                ui.scope_id().with((id_salt, "hov")),
                resp.hovered() || resp.dragged(),
                0.14,
                easing::cubic_out,
            );
            let p = ui.painter_at(rect.expand(4.0));
            let track_rect = Rect::from_min_max(
                Pos2::new(usable_l, rect.center().y - 2.5),
                Pos2::new(usable_r, rect.center().y + 2.5),
            );
            p.rect_filled(track_rect, CornerRadius::same(3), pal.border_hover);
            let thumb_x = usable_l + (*norm).clamp(0.0, 1.0) * usable_w;
            if thumb_x > usable_l + 0.5 {
                let fill_rect =
                    Rect::from_min_max(track_rect.min, Pos2::new(thumb_x, track_rect.max.y));
                p.rect_filled(
                    fill_rect,
                    CornerRadius::same(3),
                    pal.accent.lerp_to_gamma(pal.accent_hover, hov * 0.4),
                );
            }
            let thumb_c = Pos2::new(thumb_x, rect.center().y);
            let thumb_r = 7.5 + hov * 1.0;
            p.circle_filled(thumb_c, thumb_r + 2.5, pal.bg);
            p.circle_filled(thumb_c, thumb_r, Color32::WHITE);

            let (ro_rect, _) = ui.allocate_exact_size(Vec2::new(46.0, 24.0), egui::Sense::hover());
            ui.painter().text(
                Pos2::new(ro_rect.right(), ro_rect.center().y),
                egui::Align2::RIGHT_CENTER,
                readout,
                egui::FontId::monospace(12.5),
                pal.text_primary,
            );
        },
    );
    changed
}

fn minimal_slider(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    val: &mut u8,
    range: std::ops::RangeInclusive<u8>,
    suffix: &str,
) -> bool {
    let min = *range.start() as f32;
    let max = (*range.end()).max(*range.start() + 1) as f32;
    let mut norm = ((*val as f32 - min) / (max - min)).clamp(0.0, 1.0);
    let ro = format!("{val}{suffix}");
    if vodka_slider_unit(ui, pal, id_salt, &mut norm, &ro) {
        let next = (min + norm * (max - min)).round() as u8;
        if next != *val {
            *val = next;
            return true;
        }
    }
    false
}

fn draw_segmented_led_bar(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_salt: impl egui::AsIdSalt,
    fraction: f32,
    fill_color: Color32,
) {
    let smooth_frac = ui.ctx().animate_value_with_time(
        ui.scope_id().with(("led_anim", id_salt)),
        fraction.clamp(0.0, 1.0),
        0.28,
    );
    let avail_w = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, 9.0), egui::Sense::hover());
    let p = ui.painter_at(rect);
    let segments = 12usize;
    let gap = 2.0;
    let seg_w = ((rect.width() - gap * (segments as f32 - 1.0)) / segments as f32).max(2.0);
    let lit = (smooth_frac * segments as f32).round() as usize;
    for i in 0..segments {
        let sx = rect.left() + i as f32 * (seg_w + gap);
        let seg_rect =
            Rect::from_min_size(Pos2::new(sx, rect.top()), Vec2::new(seg_w, rect.height()));
        let col = if i < lit {
            fill_color
        } else {
            pal.surface.lerp_to_gamma(pal.border, 0.35)
        };
        p.rect_filled(seg_rect, CornerRadius::same(1), col);
    }
}

fn draw_telemetry_tile(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    title: &str,
    value_text: String,
    pct_tag: String,
    fraction: f32,
    bar_color: Color32,
) {
    egui::Frame::new()
        .fill(pal.surface.lerp_to_gamma(pal.card, 0.45))
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(egui::Margin::symmetric(8, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let title_w = (ui.available_width() - 36.0).max(40.0);
                ui.allocate_ui(Vec2::new(title_w, 14.0), |ui| {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title)
                                .size(9.5)
                                .monospace()
                                .strong()
                                .color(pal.text_muted),
                        )
                        .truncate(),
                    );
                });
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.label(
                        egui::RichText::new(pct_tag)
                            .size(9.5)
                            .monospace()
                            .color(pal.text_dim),
                    );
                });
            });
            ui.add_space(1.0);
            ui.label(
                egui::RichText::new(value_text)
                    .size(15.5)
                    .monospace()
                    .strong()
                    .color(pal.text_primary),
            );
            ui.add_space(3.0);
            draw_segmented_led_bar(ui, pal, title, fraction, bar_color);
        });
}

fn draw_theme_swatch_card(ui: &mut egui::Ui, theme: AppTheme, active: bool) -> bool {
    let tpal = theme.palette();
    let hov_id = ui.scope_id().with(("theme_card_hov", theme.label()));
    let is_hov = ui.rect_contains_pointer(
        ui.available_rect_before_wrap()
            .with_max_y(ui.cursor().top() + 106.0),
    );
    let hov = ui
        .ctx()
        .animate_bool_with_time_and_easing(hov_id, is_hov, 0.14, easing::cubic_out);
    let resp = egui::Frame::new()
        .fill(if tpal.is_transparent {
            Color32::from_rgb(16, 22, 36)
        } else {
            tpal.card.lerp_to_gamma(tpal.surface, hov * 0.4)
        })
        .stroke(Stroke::new(
            if active { 2.0 } else { 1.0 },
            if active {
                tpal.accent.lerp_to_gamma(tpal.accent_hover, hov * 0.5)
            } else {
                tpal.border.lerp_to_gamma(tpal.border_hover, hov)
            },
        ))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(12.0)
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            let (rect, r) =
                ui.allocate_exact_size(Vec2::new(ui.available_width(), 38.0), egui::Sense::click());
            let p = ui.painter_at(rect);
            p.rect_filled(
                rect,
                CornerRadius::same(6),
                if tpal.is_transparent {
                    Color32::from_rgb(12, 16, 28)
                } else {
                    tpal.bg
                },
            );
            p.rect_filled(
                Rect::from_min_size(rect.min + Vec2::new(6.0, 6.0), Vec2::new(36.0, 14.0)),
                CornerRadius::same(4),
                tpal.accent,
            );
            p.rect_filled(
                Rect::from_min_size(
                    rect.min + Vec2::new(48.0, 6.0),
                    Vec2::new(rect.width() - 56.0, 26.0),
                ),
                CornerRadius::same(4),
                if tpal.is_transparent {
                    Color32::from_rgb(24, 34, 52)
                } else {
                    tpal.surface
                },
            );
            p.circle_filled(
                rect.right_bottom() - Vec2::new(12.0, 10.0),
                4.0,
                tpal.accent,
            );

            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(theme.label().to_ascii_uppercase())
                        .size(12.5)
                        .strong()
                        .color(if active {
                            tpal.accent
                        } else {
                            tpal.text_primary
                        }),
                );
                if active {
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let (b_rect, _) =
                            ui.allocate_exact_size(Vec2::new(66.0, 18.0), egui::Sense::hover());
                        let bp = ui.painter_at(b_rect);
                        bp.rect_filled(b_rect, CornerRadius::same(4), tpal.accent);
                        bp.text(
                            b_rect.center(),
                            egui::Align2::CENTER_CENTER,
                            "[ ACTIVE ]",
                            egui::FontId::monospace(9.0),
                            tpal.accent_fg,
                        );
                    });
                }
            });
            ui.label(
                egui::RichText::new(theme.subtitle())
                    .size(10.5)
                    .color(tpal.text_muted),
            );
            r
        });

    paint_corner_brackets(
        &ui.painter_at(resp.response.rect.expand(2.0)),
        resp.response.rect,
        6.0,
        if active {
            tpal.accent
        } else {
            to_color32_raw(tpal.border_hover, 140)
        },
    );

    resp.inner.clicked() || resp.response.interact(egui::Sense::click()).clicked()
}

fn curve_shape_points(shape_idx: usize) -> Vec<CurvePoint> {
    match shape_idx {
        // Flat
        0 => vec![
            CurvePoint::new(0, 30),
            CurvePoint::new(50, 30),
            CurvePoint::new(75, 45),
            CurvePoint::new(90, 80),
            CurvePoint::new(100, 100),
        ],
        // Quiet
        1 => vec![
            CurvePoint::new(0, 0),
            CurvePoint::new(45, 5),
            CurvePoint::new(65, 16),
            CurvePoint::new(78, 34),
            CurvePoint::new(88, 64),
            CurvePoint::new(100, 100),
        ],
        // Balanced
        2 => vec![
            CurvePoint::new(0, 0),
            CurvePoint::new(45, 10),
            CurvePoint::new(62, 24),
            CurvePoint::new(75, 45),
            CurvePoint::new(85, 75),
            CurvePoint::new(95, 100),
        ],
        // Aggressive
        _ => vec![
            CurvePoint::new(0, 15),
            CurvePoint::new(40, 28),
            CurvePoint::new(58, 50),
            CurvePoint::new(72, 74),
            CurvePoint::new(82, 95),
            CurvePoint::new(100, 100),
        ],
    }
}

fn detect_curve_shape_idx(points: &[CurvePoint]) -> usize {
    for idx in 0..4 {
        if points == curve_shape_points(idx).as_slice() {
            return idx;
        }
    }
    4
}

fn curve_shape_pills(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    labels: &[&str],
    selected: &mut usize,
) -> bool {
    let mut changed = false;
    let font = egui::FontId::proportional(10.0);
    egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(6))
        .inner_margin(2.0)
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                for (idx, &lbl) in labels.iter().enumerate() {
                    let active = *selected == idx;
                    let tw = ui
                        .painter()
                        .layout_no_wrap(lbl.to_string(), font.clone(), pal.text_primary)
                        .size()
                        .x;
                    let pw = (tw + 11.0).ceil();
                    let pid = ui.scope_id().with(("curve_shape", idx));
                    let anim = ui.ctx().animate_bool_with_time_and_easing(
                        pid,
                        active,
                        ANIM_SPEED,
                        easing::cubic_out,
                    );
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(pw, 19.0), egui::Sense::click());
                    let hov = ui.ctx().animate_bool_with_time_and_easing(
                        pid.with("hov"),
                        resp.hovered(),
                        0.14,
                        easing::cubic_out,
                    );
                    let p = ui.painter_at(rect);
                    if active && anim > 0.85 {
                        paint_slab_pill(&p, rect, CornerRadius::same(4), pal, hov);
                    } else {
                        let fill = Color32::TRANSPARENT
                            .lerp_to_gamma(pal.surface_hover, hov)
                            .lerp_to_gamma(pal.accent, anim);
                        p.rect_filled(rect, CornerRadius::same(4), fill);
                    }
                    let tc = pal
                        .text_muted
                        .lerp_to_gamma(pal.text_primary, hov)
                        .lerp_to_gamma(pal.accent_fg, anim);
                    p.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        lbl,
                        font.clone(),
                        tc,
                    );
                    if resp.clicked() && *selected != idx {
                        *selected = idx;
                        changed = true;
                    }
                }
            });
        });
    changed
}

#[allow(clippy::too_many_arguments)]
fn draw_fan_curve_plot(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    points: &mut Vec<CurvePoint>,
    live_temp: Option<i32>,
    eval_boost: u8,
    hysteresis_c: u8,
    editable: bool,
    dragging_node: &mut Option<usize>,
) -> bool {
    let mut changed = false;
    let desired = Vec2::new(ui.available_width().max(220.0), 144.0);
    let sense = if editable {
        egui::Sense::click_and_drag()
    } else {
        egui::Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(desired, sense);
    let p = ui.painter_at(rect);

    p.rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(10, 12, 16));
    p.rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, pal.border),
        StrokeKind::Inside,
    );

    let plot = rect.shrink2(Vec2::new(36.0, 18.0));
    let map_pt = |temp_c: f32, boost_pct: f32| -> Pos2 {
        let tx = (temp_c / 100.0).clamp(0.0, 1.0);
        let ty = (boost_pct / 100.0).clamp(0.0, 1.0);
        Pos2::new(
            plot.left() + tx * plot.width(),
            plot.bottom() - ty * plot.height(),
        )
    };
    let unmap_pos = |pos: Pos2| -> CurvePoint {
        let tx = ((pos.x - plot.left()) / plot.width()).clamp(0.0, 1.0);
        let ty = ((plot.bottom() - pos.y) / plot.height()).clamp(0.0, 1.0);
        CurvePoint::new((tx * 100.0).round() as u8, (ty * 100.0).round() as u8)
    };

    const HIT_RADIUS: f32 = 12.0;
    let find_nearest = |pos: Pos2, pts: &[CurvePoint]| -> Option<usize> {
        let mut best: Option<(usize, f32)> = None;
        for (i, pt) in pts.iter().enumerate() {
            let sp = map_pt(pt.temp_c as f32, pt.boost_pct as f32);
            let d = sp.distance(pos);
            if d <= HIT_RADIUS && best.is_none_or(|(_, bd)| d < bd) {
                best = Some((i, d));
            }
        }
        best.map(|(i, _)| i)
    };

    let mut hovered_node: Option<usize> = None;
    if editable {
        if let Some(hover) = resp.hover_pos() {
            hovered_node = find_nearest(hover, points);
        }
        if resp.drag_started()
            && let Some(pos) = resp.interact_pointer_pos()
        {
            *dragging_node = find_nearest(pos, points);
        }
        if resp.dragged() {
            if let (Some(drag_idx), Some(pos)) = (*dragging_node, resp.interact_pointer_pos())
                && drag_idx < points.len()
            {
                let moved = unmap_pos(pos);
                if points[drag_idx] != moved {
                    points[drag_idx] = moved;
                    let mut indexed: Vec<(usize, CurvePoint)> =
                        points.iter().copied().enumerate().collect();
                    indexed
                        .sort_by_key(|&(orig_i, pt)| (pt.temp_c, pt.boost_pct, orig_i != drag_idx));
                    if let Some(new_idx) =
                        indexed.iter().position(|&(orig_i, _)| orig_i == drag_idx)
                    {
                        *dragging_node = Some(new_idx);
                    }
                    *points = indexed.into_iter().map(|(_, pt)| pt).collect();
                    changed = true;
                }
            }
        } else {
            *dragging_node = None;
        }
        if resp.double_clicked()
            && points.len() < 12
            && let Some(pos) = resp.interact_pointer_pos()
            && find_nearest(pos, points).is_none()
        {
            let new_pt = unmap_pos(pos);
            points.push(new_pt);
            points.sort_by_key(|pt| (pt.temp_c, pt.boost_pct));
            changed = true;
        }
        if dragging_node.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);
        } else if hovered_node.is_some() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::Grab);
        }
    }

    for step in [0, 25, 50, 75, 100] {
        let y = map_pt(0.0, step as f32).y;
        p.line_segment(
            [Pos2::new(plot.left(), y), Pos2::new(plot.right(), y)],
            Stroke::new(1.0, Color32::from_rgb(24, 28, 36)),
        );
        p.text(
            Pos2::new(plot.left() - 4.0, y),
            egui::Align2::RIGHT_CENTER,
            format!("{step}%"),
            egui::FontId::monospace(9.0),
            Color32::from_rgb(112, 120, 136),
        );
    }
    for temp in [0, 20, 40, 60, 80, 100] {
        let x = map_pt(temp as f32, 0.0).x;
        p.line_segment(
            [Pos2::new(x, plot.top()), Pos2::new(x, plot.bottom())],
            Stroke::new(1.0, Color32::from_rgb(24, 28, 36)),
        );
        p.text(
            Pos2::new(x, plot.bottom() + 9.0),
            egui::Align2::CENTER_CENTER,
            format!("{temp}°"),
            egui::FontId::monospace(9.0),
            Color32::from_rgb(112, 120, 136),
        );
    }

    // Subtle Smoothing (Hysteresis) dead-zone band extending left from live temp line
    if let Some(t) = live_temp
        && hysteresis_c > 0
    {
        let x_right = map_pt(t as f32, 0.0).x;
        let x_left = map_pt((t - hysteresis_c as i32).max(0) as f32, 0.0).x;
        if x_right > x_left + 0.5 {
            let band = Rect::from_min_max(
                Pos2::new(x_left, plot.top()),
                Pos2::new(x_right, plot.bottom()),
            );
            p.rect_filled(band, CornerRadius::ZERO, to_color32_raw(pal.accent, 15));
            p.line_segment(
                [
                    Pos2::new(x_left, plot.top()),
                    Pos2::new(x_left, plot.bottom()),
                ],
                Stroke::new(1.0, to_color32_raw(pal.accent, 42)),
            );
        }
    }

    if points.len() >= 2 {
        let screen_pts: Vec<Pos2> = points
            .iter()
            .map(|pt| map_pt(pt.temp_c as f32, pt.boost_pct as f32))
            .collect();

        // Translucent Ember Orange gradient fill under curve (~18% alpha at top -> 0% at bottom)
        let mut mesh = egui::Mesh::default();
        let top_col = to_color32_raw(pal.accent, 46);
        let bot_col = to_color32_raw(pal.accent, 0);
        for (i, &sp) in screen_pts.iter().enumerate() {
            let t_norm = ((plot.bottom() - sp.y) / plot.height().max(1.0)).clamp(0.0, 1.0);
            let c_top = to_color32_raw(pal.accent, (46.0 * t_norm).round() as u8);
            let _ = top_col;
            mesh.vertices.push(egui::epaint::Vertex {
                pos: sp,
                uv: egui::epaint::WHITE_UV,
                color: c_top,
            });
            mesh.vertices.push(egui::epaint::Vertex {
                pos: Pos2::new(sp.x, plot.bottom()),
                uv: egui::epaint::WHITE_UV,
                color: bot_col,
            });
            if i > 0 {
                let b = ((i - 1) * 2) as u32;
                mesh.indices
                    .extend_from_slice(&[b, b + 2, b + 1, b + 2, b + 3, b + 1]);
            }
        }
        p.with_clip_rect(plot).add(egui::Shape::mesh(mesh));

        for win in screen_pts.windows(2) {
            p.line_segment(
                [win[0], win[1]],
                Stroke::new(5.0, to_color32_raw(pal.accent, 40)),
            );
            p.line_segment([win[0], win[1]], Stroke::new(2.2, pal.accent));
        }
        for (idx, sp) in screen_pts.iter().enumerate() {
            let active_node = *dragging_node == Some(idx) || hovered_node == Some(idx);
            if active_node {
                p.circle_filled(*sp, 12.0, to_color32_raw(pal.accent, 34));
                p.circle_filled(*sp, 8.5, to_color32_raw(pal.accent, 72));
            }
            let r = if active_node { 6.2 } else { 4.8 };
            p.circle_filled(*sp, r, Color32::from_rgb(10, 12, 16));
            p.circle_stroke(
                *sp,
                r,
                Stroke::new(if active_node { 2.4 } else { 2.0 }, pal.accent),
            );
        }
    }

    if let Some(t) = live_temp {
        let marker_y = evaluate_curve(points, t);
        let pos = map_pt(t as f32, marker_y as f32);
        p.line_segment(
            [
                Pos2::new(pos.x, plot.top()),
                Pos2::new(pos.x, plot.bottom()),
            ],
            Stroke::new(1.2, to_color32_raw(pal.accent, 195)),
        );
        p.circle_filled(pos, 5.0, pal.accent);
        p.circle_stroke(pos, 5.0, Stroke::new(1.5, Color32::WHITE));

        // Floating Live Pill badge positioned cleanly near the vertical live line (clamped inside bounds)
        let pill_w = 114.0;
        let pill_h = 20.0;
        let pill_x = pos.x.clamp(
            plot.left() + pill_w * 0.5 + 4.0,
            plot.right() - pill_w * 0.5 - 4.0,
        );
        let pill_y = plot.top() + pill_h * 0.5 + 2.0;
        let pill_rect =
            Rect::from_center_size(Pos2::new(pill_x, pill_y), Vec2::new(pill_w, pill_h));
        p.rect_filled(pill_rect, CornerRadius::same(10), pal.card);
        p.rect_stroke(
            pill_rect,
            CornerRadius::same(10),
            Stroke::new(1.0, pal.accent),
            StrokeKind::Inside,
        );
        p.text(
            pill_rect.center(),
            egui::Align2::CENTER_CENTER,
            format!("Live {t}°C · {eval_boost}%"),
            egui::FontId::monospace(9.5),
            pal.text_primary,
        );
    }

    if let Some(idx) = dragging_node.or(hovered_node)
        && let Some(pt) = points.get(idx)
    {
        let sp = map_pt(pt.temp_c as f32, pt.boost_pct as f32);
        let tip = format!("{}°C -> {}% (Drag to adjust)", pt.temp_c, pt.boost_pct);
        let tip_w = 186.0;
        let tip_y = (sp.y - 22.0).max(rect.top() + 14.0);
        let tip_x = sp.x.clamp(
            rect.left() + tip_w * 0.5 + 6.0,
            rect.right() - tip_w * 0.5 - 6.0,
        );
        let tip_rect = Rect::from_center_size(Pos2::new(tip_x, tip_y), Vec2::new(tip_w, 20.0));
        p.rect_filled(tip_rect, CornerRadius::same(5), pal.card);
        p.rect_stroke(
            tip_rect,
            CornerRadius::same(5),
            Stroke::new(1.0, pal.accent),
            StrokeKind::Inside,
        );
        p.text(
            tip_rect.center(),
            egui::Align2::CENTER_CENTER,
            tip,
            egui::FontId::monospace(9.5),
            pal.text_primary,
        );
    }

    changed
}

fn to_color32_raw(c: Color32, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), alpha)
}

fn card_frame(pal: ThemePalette) -> egui::Frame {
    egui::Frame::new()
        .fill(pal.card)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(14.0)
}

fn to_color32(c: RgbColor, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(c.r, c.g, c.b, alpha)
}

fn draw_gradient_bar(
    ui: &mut egui::Ui,
    stops: &[RgbColor],
    height: f32,
    wrap: bool,
    reverse: bool,
    shift: f32,
    border: Color32,
) {
    let desired = Vec2::new(ui.available_width(), height);
    let (rect, _) = ui.allocate_exact_size(desired, egui::Sense::hover());
    let p = ui.painter_at(rect);

    const SLICES: usize = 48;
    let slice_w = rect.width() / SLICES as f32;
    for i in 0..SLICES {
        let u = (i as f32 + 0.5) / SLICES as f32;
        let dir_u = if reverse { 1.0 - u } else { u };
        let c = sample_gradient(stops, dir_u + shift, wrap);
        let x0 = rect.left() + i as f32 * slice_w;
        let r = Rect::from_min_max(
            Pos2::new(x0, rect.top()),
            Pos2::new(x0 + slice_w + 0.6, rect.bottom()),
        );
        p.rect_filled(r, CornerRadius::ZERO, to_color32(c, 255));
    }
    p.rect_stroke(
        rect,
        CornerRadius::same(5),
        Stroke::new(1.0, border),
        StrokeKind::Inside,
    );
}

fn preview_pill_strip(
    ui: &mut egui::Ui,
    pal: ThemePalette,
    id_prefix: &str,
    labels: &[&str],
    selected: &mut usize,
    font_size: f32,
) -> bool {
    if labels.is_empty() {
        return false;
    }
    let mut changed = false;
    let font = egui::FontId::proportional(font_size);
    let avail = ui.available_width().max(120.0);
    let gap = 4.0;
    let count = labels.len();
    let pill_w = ((avail - gap * (count as f32 - 1.0)) / count as f32).max(40.0);

    egui::Frame::new()
        .fill(pal.bg)
        .stroke(Stroke::new(1.0, pal.border))
        .corner_radius(CornerRadius::same(7))
        .inner_margin(2.0)
        .show(ui, |ui| {
            let inner_avail = ui.available_width().max(100.0);
            let pw = ((inner_avail - gap * (count as f32 - 1.0)) / count as f32).max(36.0);
            let _ = pill_w;
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = gap;
                for (idx, &lbl) in labels.iter().enumerate() {
                    let active = *selected == idx;
                    let pid = ui.scope_id().with((id_prefix, idx));
                    let anim = ui.ctx().animate_bool_with_time_and_easing(
                        pid,
                        active,
                        ANIM_SPEED,
                        easing::cubic_out,
                    );
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(pw, 21.0), egui::Sense::click());
                    let hov = ui.ctx().animate_bool_with_time_and_easing(
                        pid.with("hov"),
                        resp.hovered(),
                        0.14,
                        easing::cubic_out,
                    );
                    let p = ui.painter_at(rect);
                    if active && anim > 0.85 {
                        paint_slab_pill(&p, rect, CornerRadius::same(5), pal, hov);
                    } else {
                        let fill = Color32::TRANSPARENT
                            .lerp_to_gamma(pal.surface_hover, hov)
                            .lerp_to_gamma(pal.accent, anim);
                        p.rect_filled(rect, CornerRadius::same(5), fill);
                    }
                    let tc = pal
                        .text_muted
                        .lerp_to_gamma(pal.text_primary, hov)
                        .lerp_to_gamma(pal.accent_fg, anim);
                    p.text(
                        rect.center(),
                        egui::Align2::CENTER_CENTER,
                        lbl,
                        font.clone(),
                        tc,
                    );
                    if resp.clicked() && *selected != idx {
                        *selected = idx;
                        changed = true;
                    }
                }
            });
        });
    changed
}

fn configure_style(ctx: &egui::Context, theme: AppTheme) {
    let pal = theme.palette();
    let mut visuals = if pal.is_light {
        egui::Visuals::light()
    } else {
        egui::Visuals::dark()
    };
    visuals.window_fill = pal.bg;
    visuals.panel_fill = pal.bg;
    visuals.faint_bg_color = pal.card;
    visuals.extreme_bg_color = pal.rail;
    visuals.widgets.noninteractive.bg_fill = pal.card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.inactive.bg_fill = pal.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, pal.border);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(8);
    visuals.widgets.hovered.bg_fill = pal.surface;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, pal.accent);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(8);
    visuals.widgets.active.bg_fill = pal.accent_bg;
    visuals.widgets.active.bg_stroke = Stroke::new(1.2, pal.accent);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0, pal.text_primary);
    visuals.selection.bg_fill = pal.accent;
    visuals.selection.stroke = Stroke::new(1.0, contrast_on_accent(pal.accent));
    ctx.set_visuals(visuals);
}

pub fn run_gui(start_minimized: bool) -> Result<(), String> {
    let presets_launch_min = PresetsFile::load_or_create(&default_presets_path())
        .map(|p| p.launch_minimized)
        .unwrap_or(false);
    let start_hidden = start_minimized || presets_launch_min;

    let mut viewport = egui::ViewportBuilder::default()
        .with_inner_size([1060.0, 740.0])
        .with_min_inner_size([940.0, 640.0])
        .with_visible(!start_hidden)
        .with_transparent(true);
    if start_hidden {
        viewport = viewport
            .with_active(false)
            .with_position([-32000.0, -32000.0]);
    }
    if let Ok((rgba, width, height)) = decode_png_rgba(APP_ICON_PNG) {
        viewport = viewport.with_icon(std::sync::Arc::new(egui::IconData {
            rgba,
            width,
            height,
        }));
    }
    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        concat!(
            "AlienRGB Rust v",
            env!("CARGO_PKG_VERSION"),
            " — Detecting Hardware..."
        ),
        options,
        Box::new(move |cc| Ok(Box::new(AuroraApp::new(cc, start_hidden)))),
    )
    .map_err(|e| format!("Failed to start GUI: {e}"))
}

fn open_external_url(url: &str) {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let _ = Command::new("cmd")
            .args(["/C", "start", "", url])
            .creation_flags(CREATE_NO_WINDOW)
            .spawn();
    }
    #[cfg(not(windows))]
    {
        let _ = Command::new("xdg-open").arg(url).spawn();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_builtin_curve_shapes_and_manual_fallback() {
        for idx in 0..4 {
            let pts = curve_shape_points(idx);
            assert!(pts.len() >= 4);
            assert_eq!(detect_curve_shape_idx(&pts), idx);
        }
        let custom = vec![
            CurvePoint::new(0, 5),
            CurvePoint::new(70, 55),
            CurvePoint::new(100, 100),
        ];
        assert_eq!(detect_curve_shape_idx(&custom), 4);
    }
}
