pub mod apiv0_acpi;
pub mod apiv2;
pub mod apiv3;
pub mod apiv4;
pub mod apiv5;
pub mod sim;

use hidapi::{DeviceInfo, HidApi, HidDevice};
use serde::{Deserialize, Serialize};
use std::f32::consts::{PI, TAU};
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::process::Command;
use std::sync::Mutex;

pub const VID_ALIENWARE: u16 = 0x187C;
pub const VID_DARFON: u16 = 0x0D62;
pub const PID_AW_ELC: u16 = 0x0550;
pub const USAGE_PAGE_VENDOR: u16 = 0xFF00;
pub const USAGE_AW_ELC: u16 = 0x0001;

pub const MAX_ZONES: usize = 8;
pub const ZONE_POWER: u8 = 0;
pub const ZONE_RING: u8 = 1;
pub const ZONE_MESH_RING: u8 = 2;
pub const ZONE_SIDE_LOGO: u8 = 3;

pub const HW_MODE_COLOR: u8 = 0x00;
pub const HW_MODE_PULSE: u8 = 0x01;
pub const HW_MODE_MORPH: u8 = 0x02;

pub const STATIC_DURATION_MS: u16 = 2000;
pub const STATIC_TEMPO: u16 = 0x00FA;
pub const SMOOTH_HW_TEMPO: u16 = 0x000F;
pub const SPECTRUM_TEMPO: u16 = SMOOTH_HW_TEMPO;

#[cfg(windows)]
pub const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const SPECTRUM_PALETTE: [RgbColor; 7] = [
    RgbColor {
        r: 0xFF,
        g: 0x00,
        b: 0x00,
    },
    RgbColor {
        r: 0xFF,
        g: 0xA5,
        b: 0x00,
    },
    RgbColor {
        r: 0xFF,
        g: 0xFF,
        b: 0x00,
    },
    RgbColor {
        r: 0x00,
        g: 0xA0,
        b: 0x00,
    },
    RgbColor {
        r: 0x00,
        g: 0xBF,
        b: 0xFF,
    },
    RgbColor {
        r: 0x00,
        g: 0x00,
        b: 0xFF,
    },
    RgbColor {
        r: 0x80,
        g: 0x00,
        b: 0x80,
    },
];

pub fn default_zone_names() -> [String; MAX_ZONES] {
    [
        "Power Button".to_string(),
        "Front Small Ring".to_string(),
        "Front Mesh Ring".to_string(),
        "Side ALIENWARE Logo".to_string(),
        "Zone 4".to_string(),
        "Zone 5".to_string(),
        "Zone 6".to_string(),
        "Zone 7".to_string(),
    ]
}

pub fn default_enabled_zones() -> [bool; MAX_ZONES] {
    [true, true, true, true, false, false, false, false]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RgbColor {
    pub r: u8,
    pub g: u8,
    pub b: u8,
}

impl RgbColor {
    pub const BLACK: Self = Self { r: 0, g: 0, b: 0 };
    pub const ALIENWARE_BLUE: Self = Self {
        r: 0x00,
        g: 0xBF,
        b: 0xFF,
    };
    pub const CYBER_PINK: Self = Self {
        r: 0xFF,
        g: 0x00,
        b: 0x55,
    };
    pub const CYBER_MINT: Self = Self {
        r: 0x00,
        g: 0xFF,
        b: 0x88,
    };
    pub const TEST_GREEN: Self = Self::CYBER_MINT;

    pub fn from_hex(input: &str) -> Result<Self, String> {
        let hex = input.strip_prefix('#').unwrap_or(input);
        if hex.len() != 6 || !hex.is_ascii() {
            return Err(format!(
                "Invalid hex color '{input}': expected 6 hex digits (e.g. #00FF88 or 00FF88)"
            ));
        }
        let r = u8::from_str_radix(&hex[0..2], 16)
            .map_err(|_| format!("Invalid red component in '{input}'"))?;
        let g = u8::from_str_radix(&hex[2..4], 16)
            .map_err(|_| format!("Invalid green component in '{input}'"))?;
        let b = u8::from_str_radix(&hex[4..6], 16)
            .map_err(|_| format!("Invalid blue component in '{input}'"))?;
        Ok(Self { r, g, b })
    }

    pub fn to_hex(self) -> String {
        format!("#{:02X}{:02X}{:02X}", self.r, self.g, self.b)
    }

    pub fn to_array(self) -> [u8; 3] {
        [self.r, self.g, self.b]
    }

    pub fn from_array(rgb: [u8; 3]) -> Self {
        Self {
            r: rgb[0],
            g: rgb[1],
            b: rgb[2],
        }
    }

    pub fn scale(self, factor: f32) -> Self {
        let f = factor.clamp(0.0, 1.0);
        Self {
            r: ((self.r as f32) * f).round() as u8,
            g: ((self.g as f32) * f).round() as u8,
            b: ((self.b as f32) * f).round() as u8,
        }
    }

    pub fn lerp(self, other: Self, t: f32) -> Self {
        let t = t.clamp(0.0, 1.0);
        let inv = 1.0 - t;
        Self {
            r: (self.r as f32 * inv + other.r as f32 * t).round() as u8,
            g: (self.g as f32 * inv + other.g as f32 * t).round() as u8,
            b: (self.b as f32 * inv + other.b as f32 * t).round() as u8,
        }
    }
}

pub fn hsv_to_rgb(h: f32, s: f32, v: f32) -> RgbColor {
    let h = h.rem_euclid(1.0) * 6.0;
    let s = s.clamp(0.0, 1.0);
    let v = v.clamp(0.0, 1.0);

    let i = h.floor() as i32;
    let f = h - i as f32;
    let p = v * (1.0 - s);
    let q = v * (1.0 - s * f);
    let t = v * (1.0 - s * (1.0 - f));

    let (r, g, b) = match i.rem_euclid(6) {
        0 => (v, t, p),
        1 => (q, v, p),
        2 => (p, v, t),
        3 => (p, q, v),
        4 => (t, p, v),
        _ => (v, p, q),
    };

    RgbColor {
        r: (r * 255.0).round() as u8,
        g: (g * 255.0).round() as u8,
        b: (b * 255.0).round() as u8,
    }
}

/// Samples a 2..=4 stop color gradient at normalized position `t`.
pub fn sample_gradient(stops: &[RgbColor], t: f32, wrap: bool) -> RgbColor {
    match stops.len() {
        0 => RgbColor::BLACK,
        1 => stops[0],
        n => {
            if wrap {
                let u = t.rem_euclid(1.0) * n as f32;
                let idx = (u.floor() as usize) % n;
                let next = (idx + 1) % n;
                let frac = u - u.floor();
                stops[idx].lerp(stops[next], frac)
            } else {
                let u = t.clamp(0.0, 1.0) * (n - 1) as f32;
                let idx = (u.floor() as usize).min(n - 2);
                let frac = u - idx as f32;
                stops[idx].lerp(stops[idx + 1], frac)
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GradientStyle {
    Spatial,
    #[default]
    Flowing,
}

impl GradientStyle {
    pub fn label(self) -> &'static str {
        match self {
            Self::Spatial => "Spatial (Static)",
            Self::Flowing => "Flowing (Animated)",
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct GradientSettings {
    pub stops: Vec<RgbColor>,
    pub style: GradientStyle,
    pub reverse: bool,
    pub phase_offset: f32,
}

impl Default for GradientSettings {
    fn default() -> Self {
        Self {
            stops: vec![
                RgbColor {
                    r: 0x00,
                    g: 0xF5,
                    b: 0xFF,
                },
                RgbColor {
                    r: 0xFF,
                    g: 0x00,
                    b: 0xAA,
                },
                RgbColor {
                    r: 0x6A,
                    g: 0x00,
                    b: 0xFF,
                },
            ],
            style: GradientStyle::Flowing,
            reverse: false,
            phase_offset: 0.5,
        }
    }
}

impl GradientSettings {
    pub fn normalized_stops(&self) -> Vec<RgbColor> {
        let mut s = self.stops.clone();
        if s.is_empty() {
            s.push(RgbColor::ALIENWARE_BLUE);
        }
        if s.len() == 1 {
            s.push(RgbColor::CYBER_PINK);
        }
        s.truncate(4);
        s
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum LightingMode {
    #[default]
    Static,
    Pulse,
    Morph,
    #[serde(alias = "rainbow")]
    Spectrum,
    Wave,
    Gradient,
    Off,
}

impl LightingMode {
    pub const ALL: [Self; 7] = [
        Self::Static,
        Self::Pulse,
        Self::Morph,
        Self::Spectrum,
        Self::Wave,
        Self::Gradient,
        Self::Off,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::Static => "Static",
            Self::Pulse => "Pulse",
            Self::Morph => "Morph",
            Self::Spectrum => "Spectrum",
            Self::Wave => "Wave",
            Self::Gradient => "Gradient",
            Self::Off => "Off",
        }
    }

    pub fn is_software_streamed(self, _gradient: &GradientSettings) -> bool {
        self == Self::Wave
    }

    pub fn is_visually_animated(self, gradient: &GradientSettings) -> bool {
        matches!(
            self,
            Self::Pulse | Self::Morph | Self::Spectrum | Self::Wave
        ) || (self == Self::Gradient && gradient.style == GradientStyle::Flowing)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct LightingConfig {
    pub mode: LightingMode,
    pub colors: [RgbColor; MAX_ZONES],
    pub colors2: [RgbColor; MAX_ZONES],
    pub enabled: [bool; MAX_ZONES],
    pub names: [String; MAX_ZONES],
    pub link_zones: bool,
    pub hardware_only_sync: bool,
    pub brightness: u8,
    pub speed: u8,
    pub gradient: GradientSettings,
}

impl Default for LightingConfig {
    fn default() -> Self {
        Self {
            mode: LightingMode::Static,
            colors: [RgbColor::ALIENWARE_BLUE; MAX_ZONES],
            colors2: [RgbColor::CYBER_PINK; MAX_ZONES],
            enabled: default_enabled_zones(),
            names: default_zone_names(),
            link_zones: false,
            hardware_only_sync: false,
            brightness: 100,
            speed: 50,
            gradient: GradientSettings::default(),
        }
    }
}

impl LightingConfig {
    pub fn hardware_duration_ms(&self) -> u16 {
        let clamped = self.speed.clamp(10, 100) as f32;
        let t = (clamped - 10.0) / 90.0;
        (3000.0 - t * 2550.0).round() as u16
    }

    /// Hardware interpolation step interval (`0x000F` = 15 ms = ~66 FPS silky-smooth MCU fades).
    pub fn hardware_tempo(&self) -> u16 {
        SMOOTH_HW_TEMPO
    }

    fn cycle_hz(&self) -> f32 {
        let clamped = self.speed.clamp(10, 100) as f32;
        0.15 + ((clamped - 10.0) / 90.0) * 1.20
    }

    pub fn enabled_zone_ids(&self) -> Vec<u8> {
        (0..MAX_ZONES)
            .filter(|&i| self.enabled[i])
            .map(|i| i as u8)
            .collect()
    }

    pub fn hardware_dim_percent(&self) -> u8 {
        if self.mode == LightingMode::Off {
            100
        } else {
            100u8.saturating_sub(self.brightness.min(100))
        }
    }

    pub fn compute_frame_colors(
        &self,
        elapsed_secs: f32,
        apply_brightness: bool,
    ) -> [RgbColor; MAX_ZONES] {
        let bright = if apply_brightness {
            (self.brightness.min(100) as f32) / 100.0
        } else {
            1.0
        };
        let phase = elapsed_secs * self.cycle_hz() * TAU;
        let effective_link = self.link_zones || self.hardware_only_sync;
        let first_enabled = (0..MAX_ZONES)
            .find(|&i| self.enabled[i])
            .unwrap_or(ZONE_POWER as usize);

        match self.mode {
            LightingMode::Off => [RgbColor::BLACK; MAX_ZONES],
            LightingMode::Static => std::array::from_fn(|i| {
                if self.enabled[i] {
                    self.colors[i].scale(bright)
                } else {
                    RgbColor::BLACK
                }
            }),
            LightingMode::Pulse => {
                let breath = 0.06 + 0.94 * (0.5 - 0.5 * phase.cos());
                std::array::from_fn(|i| {
                    if self.enabled[i] {
                        let src = if self.hardware_only_sync {
                            first_enabled
                        } else {
                            i
                        };
                        self.colors[src].scale(bright * breath)
                    } else {
                        RgbColor::BLACK
                    }
                })
            }
            LightingMode::Morph => {
                let t = 0.5 - 0.5 * phase.cos();
                std::array::from_fn(|i| {
                    if self.enabled[i] {
                        let src = if self.hardware_only_sync {
                            first_enabled
                        } else {
                            i
                        };
                        self.colors[src].lerp(self.colors2[src], t).scale(bright)
                    } else {
                        RgbColor::BLACK
                    }
                })
            }
            LightingMode::Spectrum => {
                let base_hue = elapsed_secs * self.cycle_hz() * 0.35;
                std::array::from_fn(|i| {
                    if !self.enabled[i] {
                        return RgbColor::BLACK;
                    }
                    let offset = if effective_link { 0.0 } else { i as f32 * 0.16 };
                    hsv_to_rgb(base_hue + offset, 1.0, bright)
                })
            }
            LightingMode::Wave => {
                let enabled_idxs: Vec<usize> =
                    (0..MAX_ZONES).filter(|&i| self.enabled[i]).collect();
                let a = self.colors[enabled_idxs.first().copied().unwrap_or(ZONE_POWER as usize)];
                let b = self.colors[enabled_idxs.get(1).copied().unwrap_or(ZONE_RING as usize)];
                let active_count = enabled_idxs.len().max(1);
                let step = if effective_link {
                    0.0
                } else if active_count <= 2 {
                    PI
                } else {
                    TAU / active_count as f32
                };

                let mut active_idx = 0usize;
                let wave_phase = phase * 0.6;
                std::array::from_fn(|i| {
                    if !self.enabled[i] {
                        return RgbColor::BLACK;
                    }
                    let t = 0.5 + 0.5 * (wave_phase + active_idx as f32 * step).sin();
                    active_idx += 1;
                    a.lerp(b, t).scale(bright)
                })
            }
            LightingMode::Gradient => {
                let stops = self.gradient.normalized_stops();
                let active_count = self.enabled.iter().filter(|&&e| e).count().max(1);
                let offset = self.gradient.phase_offset.clamp(0.0, 1.0);
                let reverse = self.gradient.reverse;

                let mut active_idx = 0usize;
                std::array::from_fn(|i| {
                    if !self.enabled[i] {
                        return RgbColor::BLACK;
                    }
                    let color = match self.gradient.style {
                        GradientStyle::Spatial => {
                            let u = if self.link_zones || active_count <= 1 {
                                0.0
                            } else {
                                active_idx as f32 / (active_count - 1) as f32
                            };
                            let directed = if reverse { 1.0 - u } else { u };
                            if offset > 0.001 {
                                sample_gradient(&stops, directed + offset, true)
                            } else {
                                sample_gradient(&stops, directed, false)
                            }
                        }
                        GradientStyle::Flowing => {
                            let u = if effective_link {
                                0.0
                            } else {
                                active_idx as f32 / active_count as f32
                            };
                            let spread = 0.15 + 0.85 * offset;
                            let scroll = elapsed_secs * self.cycle_hz() * 0.35;
                            let dir = if reverse { 1.0 } else { -1.0 };
                            sample_gradient(&stops, u * spread + dir * scroll, true)
                        }
                    };
                    active_idx += 1;
                    color.scale(bright)
                })
            }
        }
    }

    pub fn active_stream_colors(&self, elapsed_secs: f32) -> Vec<(u8, RgbColor)> {
        let frame = self.compute_frame_colors(elapsed_secs, false);
        (0..MAX_ZONES)
            .filter(|&i| self.enabled[i])
            .map(|i| (i as u8, frame[i]))
            .collect()
    }

    pub fn hardware_actions_for_zone(&self, zone_idx: usize, for_nvm: bool) -> Vec<HardwareAction> {
        let c1 = self.colors[zone_idx];
        let c2 = self.colors2[zone_idx];
        let dur = self.hardware_duration_ms();
        let tempo = self.hardware_tempo();

        match self.mode {
            LightingMode::Off => vec![HardwareAction {
                mode: HW_MODE_COLOR,
                duration_ms: STATIC_DURATION_MS,
                tempo: STATIC_TEMPO,
                color: RgbColor::BLACK,
            }],
            LightingMode::Static => vec![HardwareAction {
                mode: HW_MODE_COLOR,
                duration_ms: STATIC_DURATION_MS,
                tempo: STATIC_TEMPO,
                color: c1,
            }],
            LightingMode::Pulse => vec![HardwareAction {
                mode: HW_MODE_PULSE,
                duration_ms: dur,
                tempo,
                color: c1,
            }],
            LightingMode::Morph => vec![
                HardwareAction {
                    mode: HW_MODE_MORPH,
                    duration_ms: dur,
                    tempo,
                    color: c1,
                },
                HardwareAction {
                    mode: HW_MODE_MORPH,
                    duration_ms: dur,
                    tempo,
                    color: c2,
                },
            ],
            LightingMode::Spectrum => {
                let shift = if self.link_zones || self.hardware_only_sync {
                    0
                } else {
                    zone_idx % 7
                };
                let spec_dur = (dur / 2).max(400);
                (0..7)
                    .map(|k| HardwareAction {
                        mode: HW_MODE_MORPH,
                        duration_ms: spec_dur,
                        tempo: SMOOTH_HW_TEMPO,
                        color: SPECTRUM_PALETTE[(k + shift) % 7],
                    })
                    .collect()
            }
            LightingMode::Gradient => {
                let spatial = self.compute_frame_colors(0.0, false)[zone_idx];
                if self.gradient.style == GradientStyle::Flowing {
                    let stops = self.gradient.normalized_stops();
                    let active_count = self.enabled.iter().filter(|&&e| e).count().max(1);
                    let active_pos = self.enabled[..zone_idx].iter().filter(|&&e| e).count();
                    let u_base = if self.link_zones || self.hardware_only_sync {
                        0.0
                    } else {
                        active_pos as f32 / active_count as f32
                    };
                    let offset = self.gradient.phase_offset.clamp(0.0, 1.0);
                    let spread = 0.15 + 0.85 * offset;
                    let dir = if self.gradient.reverse { 1.0 } else { -1.0 };
                    let count = stops.len();
                    let morph_dur = dur.max(600);
                    (0..count)
                        .map(|k| {
                            let shift = (k as f32 / count as f32) * dir;
                            HardwareAction {
                                mode: HW_MODE_MORPH,
                                duration_ms: morph_dur,
                                tempo: SMOOTH_HW_TEMPO,
                                color: sample_gradient(&stops, u_base * spread + shift, true),
                            }
                        })
                        .collect()
                } else {
                    vec![HardwareAction {
                        mode: HW_MODE_COLOR,
                        duration_ms: STATIC_DURATION_MS,
                        tempo: STATIC_TEMPO,
                        color: spatial,
                    }]
                }
            }
            LightingMode::Wave => {
                let enabled_idxs: Vec<usize> =
                    (0..MAX_ZONES).filter(|&i| self.enabled[i]).collect();
                let a = self.colors[enabled_idxs.first().copied().unwrap_or(ZONE_POWER as usize)];
                let b = self.colors[enabled_idxs.get(1).copied().unwrap_or(ZONE_RING as usize)];
                if for_nvm && !self.hardware_only_sync && !self.link_zones {
                    let (first, second) = if zone_idx.is_multiple_of(2) {
                        (a, b)
                    } else {
                        (b, a)
                    };
                    vec![
                        HardwareAction {
                            mode: HW_MODE_MORPH,
                            duration_ms: dur,
                            tempo: SMOOTH_HW_TEMPO,
                            color: first,
                        },
                        HardwareAction {
                            mode: HW_MODE_MORPH,
                            duration_ms: dur,
                            tempo: SMOOTH_HW_TEMPO,
                            color: second,
                        },
                    ]
                } else {
                    vec![
                        HardwareAction {
                            mode: HW_MODE_MORPH,
                            duration_ms: dur,
                            tempo: SMOOTH_HW_TEMPO,
                            color: a,
                        },
                        HardwareAction {
                            mode: HW_MODE_MORPH,
                            duration_ms: dur,
                            tempo: SMOOTH_HW_TEMPO,
                            color: b,
                        },
                    ]
                }
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HardwareAction {
    pub mode: u8,
    pub duration_ms: u16,
    pub tempo: u16,
    pub color: RgbColor,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElcConfig {
    pub platform_id: u16,
    pub zone_count: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiVersion {
    ApiV4,
    ApiV5,
    ApiV3,
    ApiV2,
    ApiV0Acpi,
    Unsupported,
}

impl ApiVersion {
    pub fn code(self) -> &'static str {
        match self {
            Self::ApiV4 => "APIv4",
            Self::ApiV5 => "APIv5",
            Self::ApiV3 => "APIv3",
            Self::ApiV2 => "APIv2",
            Self::ApiV0Acpi => "APIv0 ACPI",
            Self::Unsupported => "UNSUPPORTED",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerificationStatus {
    Verified,
    Experimental,
    Unsupported,
}

impl VerificationStatus {
    pub fn badge(self) -> &'static str {
        match self {
            Self::Verified => "VERIFIED",
            Self::Experimental => "EXPERIMENTAL",
            Self::Unsupported => "UNSUPPORTED",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LightingCapabilities {
    pub api_version: ApiVersion,
    pub device_profile: String,
    pub verification_status: VerificationStatus,
    pub vid_pid: Option<(u16, u16)>,
    pub max_zones: u8,
    pub supports_per_zone_effects: bool,
    pub supports_hw_brightness: bool,
    pub supports_hw_off: bool,
    pub supports_nvm_save: bool,
    pub supports_power_slot_fix: bool,
}

impl LightingCapabilities {
    pub fn is_verified(&self) -> bool {
        self.verification_status == VerificationStatus::Verified
    }
}

/// Abstract HID transport enabling zero-hardware simulation tests across all protocols.
pub trait HidTransport: Send + Sync {
    fn write_output_report(&self, data: &[u8]) -> Result<(), String>;
    fn get_input_report(&self, buf: &mut [u8]) -> Result<usize, String>;
    fn write_feature_report(&self, data: &[u8]) -> Result<(), String>;
}

pub struct RealHidTransport {
    device: Mutex<HidDevice>,
}

impl RealHidTransport {
    pub fn new(device: HidDevice) -> Self {
        Self {
            device: Mutex::new(device),
        }
    }
}

impl HidTransport for RealHidTransport {
    fn write_output_report(&self, data: &[u8]) -> Result<(), String> {
        self.device
            .lock()
            .unwrap()
            .send_output_report(data)
            .map_err(|e| format!("HID output report failed: {e}"))
    }

    fn get_input_report(&self, buf: &mut [u8]) -> Result<usize, String> {
        self.device
            .lock()
            .unwrap()
            .get_input_report(buf)
            .map_err(|e| format!("HID input report failed: {e}"))
    }

    fn write_feature_report(&self, data: &[u8]) -> Result<(), String> {
        self.device
            .lock()
            .unwrap()
            .send_feature_report(data)
            .map_err(|e| format!("HID feature report failed: {e}"))
    }
}

/// Common controller contract implemented by APIv4, APIv5, APIv3, APIv2, APIv0, and Unsupported.
pub trait LightingBackend: Send + Sync {
    fn capabilities(&self) -> LightingCapabilities;

    fn elc_config(&self) -> Option<ElcConfig> {
        None
    }

    fn firmware_version(&self) -> Option<(u8, u8, u8)> {
        None
    }

    /// True if backend requires software-paced 0x27 streaming for this config (e.g. 4-zone complex animations).
    fn uses_stream_engine(&self, config: &LightingConfig) -> bool {
        config.mode.is_software_streamed(&config.gradient)
    }

    fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String>;
    fn begin_stream_mode(&self, config: &LightingConfig) -> Result<(), String>;
    fn apply_stream_frame(&self, config: &LightingConfig, elapsed_secs: f32) -> Result<(), String>;
    fn apply_stream_frame_live(
        &self,
        config: &LightingConfig,
        start_time: std::time::Instant,
    ) -> Result<(), String> {
        self.apply_stream_frame(config, start_time.elapsed().as_secs_f32())
    }
    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String>;
    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String>;

    fn save_to_hardware(&self, _config: &LightingConfig) -> Result<(), String> {
        Err("Hardware NVM save is locked or unsupported on this controller.".to_string())
    }

    fn reset_hardware_state(&self, _power_color: RgbColor) -> Result<(), String> {
        Err("Hardware NVM reset is locked or unsupported on this controller.".to_string())
    }

    fn rebind_power_slot_to_zone0(&self, _power_color: RgbColor) -> Result<(), String> {
        Err("Power slot rebind (0x22) is only supported on verified APIv4 controllers.".to_string())
    }
}

/// Safety fallback for unverified / ambiguous / mismatched devices: zero lighting writes allowed.
pub struct UnsupportedController {
    vid_pid: Option<(u16, u16)>,
    reason: String,
}

impl UnsupportedController {
    pub fn new(vid_pid: Option<(u16, u16)>, reason: impl Into<String>) -> Self {
        Self {
            vid_pid,
            reason: reason.into(),
        }
    }
}

impl LightingBackend for UnsupportedController {
    fn capabilities(&self) -> LightingCapabilities {
        LightingCapabilities {
            api_version: ApiVersion::Unsupported,
            device_profile: self.reason.clone(),
            verification_status: VerificationStatus::Unsupported,
            vid_pid: self.vid_pid,
            max_zones: 0,
            supports_per_zone_effects: false,
            supports_hw_brightness: false,
            supports_hw_off: false,
            supports_nvm_save: false,
            supports_power_slot_fix: false,
        }
    }

    fn apply_hardware_config(&self, _config: &LightingConfig) -> Result<(), String> {
        Err(format!("Lighting writes disabled: {}", self.reason))
    }

    fn begin_stream_mode(&self, _config: &LightingConfig) -> Result<(), String> {
        Err(format!("Lighting writes disabled: {}", self.reason))
    }

    fn apply_stream_frame(
        &self,
        _config: &LightingConfig,
        _elapsed_secs: f32,
    ) -> Result<(), String> {
        Err(format!("Lighting writes disabled: {}", self.reason))
    }

    fn apply_dim_all_zones(&self, _dim_percent: u8) -> Result<(), String> {
        Err(format!("Lighting writes disabled: {}", self.reason))
    }

    fn set_test_zone_color(&self, _zone: u8, _color: RgbColor) -> Result<(), String> {
        Err(format!("Lighting writes disabled: {}", self.reason))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectedProtocol {
    ApiV4,
    ApiV5,
    ApiV3,
    ApiV2,
    ApiV0Acpi,
    Unsupported,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DeviceEvidence {
    pub vid: Option<u16>,
    pub pid: Option<u16>,
    pub usage_page: Option<u16>,
    pub usage: Option<u16>,
    pub interface_number: Option<i32>,
    pub product_string: Option<String>,
    pub output_len: Option<usize>,
    pub feature_len: Option<usize>,
    pub platform_id: Option<u16>,
    pub firmware_version: Option<(u8, u8, u8)>,
    pub acpi_lighting_available: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DetectionDecision {
    pub protocol: DetectedProtocol,
    pub verification: VerificationStatus,
}

/// Multi-evidence classification combining VID:PID, usage page/usage, report type/length,
/// platform ID, firmware version, and ACPI availability. Ambiguous hardware defaults to UNSUPPORTED.
pub fn classify_multi_evidence(ev: &DeviceEvidence) -> DetectionDecision {
    let (Some(vid), Some(pid)) = (ev.vid, ev.pid) else {
        return if ev.acpi_lighting_available {
            DetectionDecision {
                protocol: DetectedProtocol::ApiV0Acpi,
                verification: VerificationStatus::Experimental,
            }
        } else {
            DetectionDecision {
                protocol: DetectedProtocol::Unsupported,
                verification: VerificationStatus::Unsupported,
            }
        };
    };

    if !is_scan_vendor(vid) {
        return DetectionDecision {
            protocol: DetectedProtocol::Unsupported,
            verification: VerificationStatus::Unsupported,
        };
    }

    let up = ev.usage_page.unwrap_or(0);
    let usage = ev.usage.unwrap_or(0);

    // 1. Confirmed AW-ELC APIv4 hardware (0x187C:0x0550, UsagePage=0xFF00, Usage=0x0001).
    if is_confirmed_aw_elc(vid, pid, up, usage) {
        if let Some(olen) = ev.output_len
            && olen != apiv4::HIDAPI_REPORT_LEN
            && olen != apiv4::AW_ELC_REPORT_LEN
        {
            return DetectionDecision {
                protocol: DetectedProtocol::Unsupported,
                verification: VerificationStatus::Unsupported,
            };
        }
        let known_r12_platform = matches!(ev.platform_id, None | Some(apiv4::PLATFORM_AURORA_R12));
        let known_r12_fw = matches!(ev.firmware_version, None | Some((1, _, _)));
        let verification = if known_r12_platform && known_r12_fw {
            VerificationStatus::Verified
        } else {
            VerificationStatus::Experimental
        };
        return DetectionDecision {
            protocol: DetectedProtocol::ApiV4,
            verification,
        };
    }

    // 2. APIv5: Per-key laptop HID requiring BOTH matching VID/PID family AND 64-byte Feature report.
    let v5_pid_match =
        vid == VID_DARFON || (vid == VID_ALIENWARE && matches!(pid, 0x0551..=0x0565));
    let v5_len_match = matches!(
        ev.feature_len,
        Some(apiv5::AW_ELC_V5_REPORT_LEN | apiv5::HIDAPI_V5_REPORT_LEN)
    );
    if v5_pid_match && v5_len_match && up == USAGE_PAGE_VENDOR {
        return DetectionDecision {
            protocol: DetectedProtocol::ApiV5,
            verification: VerificationStatus::Experimental,
        };
    }

    // 3. APIv3: 12-byte HID (Alienware 17 R5), requiring matching PID family + 12-byte report length.
    let v3_pid_match = vid == VID_ALIENWARE && matches!(pid, 0x0528..=0x054F);
    let v3_len_match = ev.output_len == Some(apiv3::APIV3_REPORT_LEN)
        || ev.feature_len == Some(apiv3::APIV3_REPORT_LEN);
    if v3_pid_match && v3_len_match && up == USAGE_PAGE_VENDOR {
        return DetectionDecision {
            protocol: DetectedProtocol::ApiV3,
            verification: VerificationStatus::Experimental,
        };
    }

    // 4. APIv2: 9-byte 4-bit legacy HID (M14x, 13 R2, 15 R2), requiring matching PID + 9-byte report.
    let v2_pid_match = vid == VID_ALIENWARE && matches!(pid, 0x0511..=0x0527);
    let v2_len_match = ev.output_len == Some(apiv2::APIV2_REPORT_LEN)
        || ev.feature_len == Some(apiv2::APIV2_REPORT_LEN);
    if v2_pid_match && v2_len_match && up == USAGE_PAGE_VENDOR {
        return DetectionDecision {
            protocol: DetectedProtocol::ApiV2,
            verification: VerificationStatus::Experimental,
        };
    }

    // Missing or ambiguous evidence defaults strictly to UNSUPPORTED (never guess from report length alone).
    DetectionDecision {
        protocol: DetectedProtocol::Unsupported,
        verification: VerificationStatus::Unsupported,
    }
}

/// Inspects an open HID device's report descriptor to infer max Output/Feature report byte size.
fn infer_report_lengths(dev: &HidDevice) -> (Option<usize>, Option<usize>) {
    let mut desc = [0u8; 512];
    let Ok(n) = dev.get_report_descriptor(&mut desc) else {
        return (None, None);
    };
    let slice = &desc[..n];
    let mut report_size_bits: u32 = 8;
    let mut report_count: u32 = 0;
    let mut has_report_id = false;
    let mut max_out: Option<usize> = None;
    let mut max_feat: Option<usize> = None;
    let mut i = 0usize;

    while i < slice.len() {
        let prefix = slice[i];
        i += 1;
        if prefix == 0xFE {
            if i + 1 >= slice.len() {
                break;
            }
            let len = slice[i] as usize;
            i += 2 + len;
            continue;
        }
        let size = match prefix & 0x03 {
            0 => 0,
            1 => 1,
            2 => 2,
            _ => 4,
        };
        if i + size > slice.len() {
            break;
        }
        let mut val: u32 = 0;
        for b in 0..size {
            val |= (slice[i + b] as u32) << (8 * b);
        }
        i += size;

        let item_type = (prefix >> 2) & 0x03;
        let tag = (prefix >> 4) & 0x0F;
        match (item_type, tag) {
            (1, 0x7) => report_size_bits = val,
            (1, 0x9) => report_count = val,
            (1, 0x8) => has_report_id = true,
            (0, 0x9) => {
                let bytes =
                    ((report_size_bits * report_count) / 8) as usize + usize::from(has_report_id);
                max_out = Some(max_out.unwrap_or(0).max(bytes));
            }
            (0, 0xB) => {
                let bytes =
                    ((report_size_bits * report_count) / 8) as usize + usize::from(has_report_id);
                max_feat = Some(max_feat.unwrap_or(0).max(bytes));
            }
            _ => {}
        }
    }
    (max_out, max_feat)
}

/// Multi-evidence dispatcher selecting APIv4, APIv5, APIv3, APIv2, ACPI APIv0, or Unsupported.
pub fn open_best_backend(api: &HidApi) -> Result<Box<dyn LightingBackend>, String> {
    // 1. Prioritize confirmed AW-ELC APIv4 (0x187C:0x0550) so Aurora R12/R14 never bind elsewhere.
    if let Ok(ctrl) = apiv4::AwElcController::open(api) {
        return Ok(Box::new(ctrl));
    }

    // 2. Scan remaining Alienware/Darfon vendor HID devices with multi-evidence verification.
    let mut candidates: Vec<&DeviceInfo> = api
        .device_list()
        .filter(|d| is_scan_vendor(d.vendor_id()) && d.usage_page() == USAGE_PAGE_VENDOR)
        .collect();
    candidates.sort_by_key(|d| std::cmp::Reverse(d.product_id()));

    let mut unsupported_fallback: Option<UnsupportedController> = None;

    for info in candidates {
        let Ok(dev) = api.open_path(info.path()) else {
            continue;
        };
        let (out_len, feat_len) = infer_report_lengths(&dev);
        let ev = DeviceEvidence {
            vid: Some(info.vendor_id()),
            pid: Some(info.product_id()),
            usage_page: Some(info.usage_page()),
            usage: Some(info.usage()),
            interface_number: Some(info.interface_number()),
            product_string: info.product_string().map(str::to_string),
            output_len: out_len,
            feature_len: feat_len,
            platform_id: None,
            firmware_version: None,
            acpi_lighting_available: false,
        };
        let decision = classify_multi_evidence(&ev);
        match decision.protocol {
            DetectedProtocol::ApiV4 => {
                return Ok(Box::new(apiv4::AwElcController::from_hid_device(dev)));
            }
            DetectedProtocol::ApiV5 => {
                return Ok(Box::new(apiv5::ApiV5Controller::from_hid_device(
                    dev,
                    info.vendor_id(),
                    info.product_id(),
                )));
            }
            DetectedProtocol::ApiV3 => {
                return Ok(Box::new(apiv3::ApiV3Controller::from_hid_device(
                    dev,
                    info.vendor_id(),
                    info.product_id(),
                )));
            }
            DetectedProtocol::ApiV2 => {
                return Ok(Box::new(apiv2::ApiV2Controller::from_hid_device(
                    dev,
                    info.vendor_id(),
                    info.product_id(),
                )));
            }
            DetectedProtocol::ApiV0Acpi => {}
            DetectedProtocol::Unsupported => {
                if unsupported_fallback.is_none() {
                    unsupported_fallback = Some(UnsupportedController::new(
                        Some((info.vendor_id(), info.product_id())),
                        format!(
                            "Ambiguous HID device (0x{:04X}:0x{:04X})",
                            info.vendor_id(),
                            info.product_id()
                        ),
                    ));
                }
            }
        }
    }

    // 3. Fallback to legacy Aurora R7 / ACPI WMI lighting if explicitly detected.
    if let Ok(acpi) = apiv0_acpi::ApiV0AcpiController::probe_open() {
        return Ok(Box::new(acpi));
    }

    if let Some(unsup) = unsupported_fallback {
        return Ok(Box::new(unsup));
    }

    Err(
        "No compatible AlienFX lighting controller detected. Close AWCC/OpenRGB or check USB connection."
            .to_string(),
    )
}

pub fn apply_config_once(config: &LightingConfig) -> Result<(), String> {
    let api = HidApi::new().map_err(|e| format!("Failed to initialize HID API: {e}"))?;
    let backend = open_best_backend(&api)?;
    if backend.uses_stream_engine(config) {
        backend.begin_stream_mode(config)?;
        backend.apply_stream_frame(config, 0.0)
    } else {
        backend.apply_hardware_config(config)
    }
}

pub fn is_scan_vendor(vid: u16) -> bool {
    vid == VID_ALIENWARE || vid == VID_DARFON
}

pub fn is_confirmed_aw_elc(vid: u16, pid: u16, usage_page: u16, usage: u16) -> bool {
    vid == VID_ALIENWARE
        && pid == PID_AW_ELC
        && usage_page == USAGE_PAGE_VENDOR
        && usage == USAGE_AW_ELC
}

/// Checks for running AWCC / third-party AlienFX lighting processes without terminating anything.
pub fn detect_awcc_processes() -> Vec<&'static str> {
    let mut cmd = Command::new("tasklist");
    cmd.args(["/FO", "CSV", "/NH"]);
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let Ok(output) = cmd.output() else {
        return Vec::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    [
        "AWCC.exe",
        "AWCC.Service.exe",
        "AWFXDisp.exe",
        "alienrgb-gui.exe",
        "alienfx-gui.exe",
        "OpenRGB.exe",
        "SignalRGB.exe",
    ]
    .into_iter()
    .filter(|name| {
        text.lines().any(|line| {
            line.to_ascii_lowercase()
                .contains(&name.to_ascii_lowercase())
        })
    })
    .collect()
}

pub fn warn_if_awcc_running() {
    let matches = detect_awcc_processes();
    if !matches.is_empty() {
        eprintln!(
            "Warning: Conflicting RGB lighting process(es) detected ({}). Close AWCC, alienrgb-gui, OpenRGB, or SignalRGB if device access fails or colors flicker/revert.",
            matches.join(", ")
        );
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct AwccServiceStatus {
    pub installed: bool,
    pub service_name: String,
    pub disabled: bool,
    pub running: bool,
}

const AWCC_SERVICE_CANDIDATES: &[&str] = &["AWCCService", "AWCC.Service", "AlienwareFusionService"];

#[cfg(windows)]
fn run_sc(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("sc");
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    cmd.output()
}

pub fn parse_sc_service_state(qc_stdout: &str, query_stdout: &str) -> (bool, bool) {
    let qc_upper = qc_stdout.to_ascii_uppercase();
    let disabled = qc_upper.contains("DISABLED");
    let q_upper = query_stdout.to_ascii_uppercase();
    let running = q_upper.contains("RUNNING");
    (disabled, running)
}

#[cfg(windows)]
pub fn query_awcc_service() -> AwccServiceStatus {
    for &svc in AWCC_SERVICE_CANDIDATES {
        let Ok(qc) = run_sc(&["qc", svc]) else {
            continue;
        };
        if !qc.status.success() {
            continue;
        }
        let q_out = run_sc(&["query", svc])
            .ok()
            .map(|o| String::from_utf8_lossy(&o.stdout).to_string())
            .unwrap_or_default();
        let qc_out = String::from_utf8_lossy(&qc.stdout);
        let (disabled, running) = parse_sc_service_state(&qc_out, &q_out);
        return AwccServiceStatus {
            installed: true,
            service_name: svc.to_string(),
            disabled,
            running,
        };
    }
    AwccServiceStatus::default()
}

#[cfg(not(windows))]
pub fn query_awcc_service() -> AwccServiceStatus {
    AwccServiceStatus::default()
}

#[cfg(windows)]
pub fn set_awcc_service_disabled(disable: bool) -> Result<AwccServiceStatus, String> {
    let status = query_awcc_service();
    if !status.installed {
        return Ok(status);
    }
    let svc = status.service_name.as_str();
    if disable {
        let _ = run_sc(&["stop", svc]);
        let cfg = run_sc(&["config", svc, "start=", "disabled"])
            .map_err(|e| format!("Failed to update {svc}: {e}"))?;
        if !cfg.status.success() {
            let msg = String::from_utf8_lossy(&cfg.stdout).trim().to_string();
            return Err(if msg.is_empty() {
                format!("Could not disable {svc} (Administrator required).")
            } else {
                msg
            });
        }
    } else {
        let cfg = run_sc(&["config", svc, "start=", "auto"])
            .map_err(|e| format!("Failed to update {svc}: {e}"))?;
        if !cfg.status.success() {
            let msg = String::from_utf8_lossy(&cfg.stdout).trim().to_string();
            return Err(if msg.is_empty() {
                format!("Could not enable {svc} (Administrator required).")
            } else {
                msg
            });
        }
        let _ = run_sc(&["start", svc]);
    }
    Ok(query_awcc_service())
}

#[cfg(not(windows))]
pub fn set_awcc_service_disabled(_disable: bool) -> Result<AwccServiceStatus, String> {
    Ok(AwccServiceStatus::default())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hex_colors() {
        assert_eq!(
            RgbColor::from_hex("#00FF88"),
            Ok(RgbColor {
                r: 0x00,
                g: 0xFF,
                b: 0x88
            })
        );
        assert_eq!(
            RgbColor::from_hex("ff0055"),
            Ok(RgbColor {
                r: 0xFF,
                g: 0x00,
                b: 0x55
            })
        );
        assert_eq!(RgbColor::from_hex("#00FF88").unwrap().to_hex(), "#00FF88");
        assert!(RgbColor::from_hex("#FFF").is_err());
        assert!(RgbColor::from_hex("GGGGGG").is_err());
    }

    #[test]
    fn matches_only_confirmed_aw_elc() {
        assert!(is_confirmed_aw_elc(0x187C, 0x0550, 0xFF00, 0x0001));
        assert!(!is_confirmed_aw_elc(0x187C, 0x0551, 0xFF00, 0x0001));
        assert!(!is_confirmed_aw_elc(0x187C, 0x0550, 0x0001, 0x0001));
    }

    #[test]
    fn interpolates_gradient_stops_and_wraps_cleanly() {
        let stops = vec![
            RgbColor { r: 255, g: 0, b: 0 },
            RgbColor { r: 0, g: 255, b: 0 },
            RgbColor { r: 0, g: 0, b: 255 },
            RgbColor {
                r: 255,
                g: 255,
                b: 255,
            },
        ];
        assert_eq!(sample_gradient(&stops, 0.0, false), stops[0]);
        assert_eq!(sample_gradient(&stops, 1.0, false), stops[3]);
        assert_eq!(
            sample_gradient(&stops[..2], 0.5, false),
            RgbColor {
                r: 128,
                g: 128,
                b: 0
            }
        );
        assert_eq!(sample_gradient(&stops, 1.0, true), stops[0]);
        let seam = sample_gradient(&stops, 0.875, true);
        assert_eq!(
            seam,
            RgbColor {
                r: 255,
                g: 128,
                b: 128
            }
        );
    }

    #[test]
    fn distributes_four_stop_gradient_across_four_zones() {
        let mut cfg = LightingConfig::default();
        assert_eq!(cfg.enabled_zone_ids(), vec![0, 1, 2, 3]);
        assert_eq!(default_zone_names()[3], "Side ALIENWARE Logo");

        cfg.mode = LightingMode::Gradient;
        cfg.gradient = GradientSettings {
            stops: vec![
                RgbColor { r: 255, g: 0, b: 0 },
                RgbColor { r: 0, g: 255, b: 0 },
                RgbColor { r: 0, g: 0, b: 255 },
                RgbColor {
                    r: 255,
                    g: 255,
                    b: 255,
                },
            ],
            style: GradientStyle::Spatial,
            reverse: false,
            phase_offset: 0.0,
        };

        let spatial = cfg.active_stream_colors(0.0);
        assert_eq!(
            spatial,
            vec![
                (0, RgbColor { r: 255, g: 0, b: 0 }),
                (1, RgbColor { r: 0, g: 255, b: 0 }),
                (2, RgbColor { r: 0, g: 0, b: 255 }),
                (
                    3,
                    RgbColor {
                        r: 255,
                        g: 255,
                        b: 255
                    }
                ),
            ]
        );

        cfg.gradient.reverse = true;
        let rev = cfg.active_stream_colors(0.0);
        assert_eq!(
            rev[0].1,
            RgbColor {
                r: 255,
                g: 255,
                b: 255
            }
        );
        assert_eq!(rev[3].1, RgbColor { r: 255, g: 0, b: 0 });

        cfg.gradient.style = GradientStyle::Flowing;
        assert!(!cfg.mode.is_software_streamed(&cfg.gradient));
        let actions = cfg.hardware_actions_for_zone(0, false);
        assert_eq!(actions.len(), 4);
        assert!(
            actions
                .iter()
                .all(|a| a.mode == HW_MODE_MORPH && a.tempo == SMOOTH_HW_TEMPO)
        );
        let f0 = cfg.active_stream_colors(0.0);
        let f1 = cfg.active_stream_colors(0.5);
        assert_eq!(f0.len(), 4);
        assert_ne!(f0, f1);
    }

    #[test]
    fn parses_sc_service_disabled_and_running_states() {
        let qc_disabled = "SERVICE_NAME: AWCCService\n        START_TYPE         : 4   DISABLED\n";
        let q_stopped = "        STATE              : 1  STOPPED\n";
        assert_eq!(
            parse_sc_service_state(qc_disabled, q_stopped),
            (true, false)
        );

        let qc_auto = "SERVICE_NAME: AWCCService\n        START_TYPE         : 2   AUTO_START\n";
        let q_running = "        STATE              : 4  RUNNING\n";
        assert_eq!(parse_sc_service_state(qc_auto, q_running), (false, true));
    }
}
