use nvml_wrapper::{Nvml, enum_wrappers::device::TemperatureSensor};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, ERROR_SUCCESS, RPC_E_CHANGED_MODE};
#[cfg(windows)]
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
    CoInitializeSecurity, CoSetProxyBlanket, CoUninitialize, EOAC_NONE, RPC_C_AUTHN_LEVEL_CALL,
    RPC_C_AUTHN_LEVEL_DEFAULT, RPC_C_IMP_LEVEL_IMPERSONATE,
};
#[cfg(windows)]
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_READ, REG_BINARY, REG_DWORD, RegCloseKey, RegEnumValueW,
    RegOpenKeyExW,
};
#[cfg(windows)]
use windows::Win32::System::Variant::{VARIANT, VT_BSTR, VT_I4, VT_UI4, VariantClear};
#[cfg(windows)]
use windows::Win32::System::Wmi::{
    IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
#[cfg(windows)]
use windows::core::{BSTR, PCWSTR};

pub const FAN_POLL_INTERVAL: Duration = Duration::from_millis(1500);
pub const TEST_FAN_DURATION: Duration = Duration::from_secs(8);
pub const MAX_CONSECUTIVE_WMI_FAILURES: u8 = 3;
pub const SENSOR_ID_NVIDIA_GPU: u32 = 0x1000_0001;

const THERMAL_OP_SYS_DESC: u32 = 0x02;
const THERMAL_OP_GET_ID: u32 = 0x03;
const THERMAL_OP_GET_TEMP: u32 = 0x04;
const THERMAL_OP_GET_RPM: u32 = 0x05;
const THERMAL_OP_GET_MAX_RPM: u32 = 0x09;
const THERMAL_OP_GET_POWER: u32 = 0x0B;
const THERMAL_OP_GET_BOOST: u32 = 0x0C;

const CONTROL_OP_SET_POWER: u32 = 0x01;
const CONTROL_OP_SET_BOOST: u32 = 0x02;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FanProfileKind {
    #[default]
    Curve,
    MaxCool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct CurvePoint {
    pub temp_c: u8,
    pub boost_pct: u8,
}

impl CurvePoint {
    pub const fn new(temp_c: u8, boost_pct: u8) -> Self {
        Self {
            temp_c: if temp_c > 110 { 110 } else { temp_c },
            boost_pct: if boost_pct > 100 { 100 } else { boost_pct },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanSensorCurve {
    pub sensor_id: u32,
    pub sensor_label: String,
    #[serde(default = "default_true")]
    pub enabled: bool,
    pub points: Vec<CurvePoint>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanChannelConfig {
    pub fan_index: usize,
    pub name: String,
    #[serde(default = "default_max_boost")]
    pub max_boost: u8,
    #[serde(default)]
    pub expected_max_rpm: u16,
    /// Optional fixed manual override % (`None` = follow active curve/profile).
    #[serde(default)]
    pub manual_override: Option<u8>,
    /// Primary sensor ID linked to this fan's active curve.
    #[serde(default = "default_cpu_sensor_id")]
    pub linked_sensor_id: u32,
    /// One or more sensor curves (single curve for standard profiles, multi-sensor if imported from Alienfan).
    pub curves: Vec<FanSensorCurve>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanProfileData {
    pub name: String,
    #[serde(default)]
    pub builtin: bool,
    #[serde(default)]
    pub kind: FanProfileKind,
    #[serde(default = "default_hysteresis")]
    pub hysteresis_c: u8,
    #[serde(default = "default_response_delay_ms")]
    pub response_delay_ms: u32,
    pub fans: Vec<FanChannelConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FanConfig {
    #[serde(default = "default_profile_name")]
    pub active_profile: String,
    #[serde(default)]
    pub active: bool,
    #[serde(default)]
    pub last_power_stage: u32,
    #[serde(default)]
    pub calibrated_max_rpms: Vec<u32>,
    #[serde(default = "default_fan_profiles")]
    pub profiles: Vec<FanProfileData>,
}

fn default_true() -> bool {
    true
}

fn default_max_boost() -> u8 {
    100
}

fn default_cpu_sensor_id() -> u32 {
    257
}

fn default_hysteresis() -> u8 {
    3
}

fn default_response_delay_ms() -> u32 {
    1500
}

fn default_profile_name() -> String {
    "Balanced".to_string()
}

pub fn sensor_display_name(sensor_id: u32) -> String {
    match sensor_id {
        257 => "CPU Package (257)".to_string(),
        258 => "CPU Core (258)".to_string(),
        259 => "Ambient / System (259)".to_string(),
        260 => "Memory / PCH (260)".to_string(),
        261 => "VRM (261)".to_string(),
        262 => "Chassis / PCIe (262)".to_string(),
        SENSOR_ID_NVIDIA_GPU => "NVIDIA GPU (NVML)".to_string(),
        other => format!("Sensor {other} (0x{other:04X})"),
    }
}

pub fn format_nvidia_gpu_label(raw_name: &str) -> String {
    let trimmed = raw_name
        .trim()
        .strip_prefix("NVIDIA GeForce ")
        .or_else(|| raw_name.trim().strip_prefix("NVIDIA "))
        .unwrap_or(raw_name.trim());
    if trimmed.is_empty() {
        "NVIDIA GPU (NVML)".to_string()
    } else if trimmed.to_ascii_uppercase().contains("GPU") {
        format!("{trimmed} (NVML)")
    } else {
        format!("{trimmed} GPU (NVML)")
    }
}

fn poll_nvml_gpu_temp(nvml: &Option<Nvml>) -> Option<SensorReading> {
    let instance = nvml.as_ref()?;
    let device = instance.device_by_index(0).ok()?;
    let temp = device.temperature(TemperatureSensor::Gpu).ok()? as i32;
    let label = device
        .name()
        .map(|n| format_nvidia_gpu_label(&n))
        .unwrap_or_else(|_| sensor_display_name(SENSOR_ID_NVIDIA_GPU));
    Some(SensorReading {
        sensor_id: SENSOR_ID_NVIDIA_GPU,
        name: label,
        temp_c: temp,
    })
}

pub fn default_fan_name(fan_index: usize, fan_id: u32) -> String {
    match fan_index {
        0 => format!("Fan 0 (Top / CPU • 0x{fan_id:02X})"),
        1 => format!("Fan 1 (Front / Chassis • 0x{fan_id:02X})"),
        _ => format!("Fan {fan_index} (0x{fan_id:02X})"),
    }
}

fn make_standard_fans(points: Vec<CurvePoint>) -> Vec<FanChannelConfig> {
    vec![
        FanChannelConfig {
            fan_index: 0,
            name: "Fan 0 (Top / CPU)".to_string(),
            max_boost: 100,
            expected_max_rpm: 4107,
            manual_override: None,
            linked_sensor_id: 257,
            curves: vec![FanSensorCurve {
                sensor_id: 257,
                sensor_label: sensor_display_name(257),
                enabled: true,
                points: points.clone(),
            }],
        },
        FanChannelConfig {
            fan_index: 1,
            name: "Fan 1 (Front / Chassis)".to_string(),
            max_boost: 100,
            expected_max_rpm: 4450,
            manual_override: None,
            linked_sensor_id: 259,
            curves: vec![FanSensorCurve {
                sensor_id: 259,
                sensor_label: sensor_display_name(259),
                enabled: true,
                points,
            }],
        },
    ]
}

pub fn default_fan_profiles() -> Vec<FanProfileData> {
    vec![
        FanProfileData {
            name: "Quiet".to_string(),
            builtin: true,
            kind: FanProfileKind::Curve,
            hysteresis_c: 4,
            response_delay_ms: 2000,
            fans: make_standard_fans(vec![
                CurvePoint::new(0, 0),
                CurvePoint::new(45, 5),
                CurvePoint::new(62, 18),
                CurvePoint::new(75, 38),
                CurvePoint::new(85, 70),
                CurvePoint::new(95, 100),
            ]),
        },
        FanProfileData {
            name: "Balanced".to_string(),
            builtin: true,
            kind: FanProfileKind::Curve,
            hysteresis_c: 3,
            response_delay_ms: 1500,
            fans: make_standard_fans(vec![
                CurvePoint::new(0, 0),
                CurvePoint::new(38, 12),
                CurvePoint::new(55, 30),
                CurvePoint::new(70, 58),
                CurvePoint::new(82, 85),
                CurvePoint::new(90, 100),
            ]),
        },
        FanProfileData {
            name: "Performance".to_string(),
            builtin: true,
            kind: FanProfileKind::Curve,
            hysteresis_c: 2,
            response_delay_ms: 750,
            fans: make_standard_fans(vec![
                CurvePoint::new(0, 15),
                CurvePoint::new(35, 35),
                CurvePoint::new(52, 55),
                CurvePoint::new(68, 82),
                CurvePoint::new(78, 100),
                CurvePoint::new(100, 100),
            ]),
        },
        FanProfileData {
            name: "Max Cool".to_string(),
            builtin: true,
            kind: FanProfileKind::MaxCool,
            hysteresis_c: 0,
            response_delay_ms: 0,
            fans: make_standard_fans(vec![CurvePoint::new(0, 100), CurvePoint::new(100, 100)]),
        },
    ]
}

impl Default for FanConfig {
    fn default() -> Self {
        Self {
            active_profile: default_profile_name(),
            active: false,
            last_power_stage: 0,
            calibrated_max_rpms: Vec::new(),
            profiles: default_fan_profiles(),
        }
    }
}

fn cap_trimmed_str(s: &str, max_chars: usize) -> String {
    s.trim().chars().take(max_chars).collect()
}

impl FanConfig {
    pub fn ensure_builtins(&mut self) {
        for def in default_fan_profiles() {
            if !self
                .profiles
                .iter()
                .any(|p| p.name.eq_ignore_ascii_case(&def.name))
            {
                self.profiles.push(def);
            }
        }
        // Migrate old sensor 262 label to Chassis / PCIe (262)
        for prof in &mut self.profiles {
            for fan in &mut prof.fans {
                for curve in &mut fan.curves {
                    if curve.sensor_id == 262 && curve.sensor_label == "GPU / Chassis (262)" {
                        curve.sensor_label = sensor_display_name(262);
                    }
                }
            }
        }
        if self.active_profile_ref().is_none() {
            self.active_profile = self
                .profiles
                .iter()
                .find(|p| p.name.eq_ignore_ascii_case("Balanced"))
                .or_else(|| self.profiles.first())
                .map(|p| p.name.clone())
                .unwrap_or_else(default_profile_name);
        }
    }

    pub fn active_profile_ref(&self) -> Option<&FanProfileData> {
        self.profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&self.active_profile))
    }

    pub fn active_profile_mut(&mut self) -> Option<&mut FanProfileData> {
        let target = self.active_profile.clone();
        self.profiles
            .iter_mut()
            .find(|p| p.name.eq_ignore_ascii_case(&target))
    }

    pub fn select_profile(&mut self, name: &str) -> Result<(), String> {
        if let Some(found) = self
            .profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(name))
        {
            self.active_profile = found.name.clone();
            self.active = true;
            Ok(())
        } else {
            Err(format!("Fan profile '{name}' not found"))
        }
    }

    /// Creates a new custom profile cloned from the active profile's curves.
    pub fn create_profile(&mut self, requested_name: &str) -> Result<String, String> {
        let name = requested_name.trim().to_string();
        if name.is_empty() {
            return Err("Profile name cannot be empty.".to_string());
        }
        if self
            .profiles
            .iter()
            .any(|p| p.name.eq_ignore_ascii_case(&name))
        {
            return Err(format!("A profile named '{name}' already exists."));
        }

        let mut new_prof = self
            .active_profile_ref()
            .cloned()
            .unwrap_or_else(|| default_fan_profiles()[1].clone());
        new_prof.name = name.clone();
        new_prof.builtin = false;
        if new_prof.kind == FanProfileKind::MaxCool {
            new_prof.kind = FanProfileKind::Curve;
        }
        self.profiles.push(new_prof);
        self.active_profile = name.clone();
        self.active = true;
        Ok(name)
    }

    /// Renames a custom/imported profile (built-in profiles cannot be renamed).
    pub fn rename_active_profile(&mut self, new_name: &str) -> Result<String, String> {
        let clean = new_name.trim().to_string();
        if clean.is_empty() {
            return Err("New profile name cannot be empty.".to_string());
        }
        let cur_idx = self
            .profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&self.active_profile))
            .ok_or_else(|| "Active profile not found.".to_string())?;
        if self.profiles[cur_idx].builtin {
            return Err(
                "Built-in profiles cannot be renamed. Create a custom profile with + New."
                    .to_string(),
            );
        }
        if self
            .profiles
            .iter()
            .enumerate()
            .any(|(i, p)| i != cur_idx && p.name.eq_ignore_ascii_case(&clean))
        {
            return Err(format!("A profile named '{clean}' already exists."));
        }
        self.profiles[cur_idx].name = clean.clone();
        self.active_profile = clean.clone();
        Ok(clean)
    }

    /// Deletes the active custom/imported profile and selects Balanced.
    pub fn delete_active_profile(&mut self) -> Result<String, String> {
        let cur_idx = self
            .profiles
            .iter()
            .position(|p| p.name.eq_ignore_ascii_case(&self.active_profile))
            .ok_or_else(|| "Active profile not found.".to_string())?;
        if self.profiles[cur_idx].builtin {
            return Err("Built-in profiles cannot be deleted.".to_string());
        }
        let removed = self.profiles.remove(cur_idx).name;
        self.active_profile = self
            .profiles
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case("Balanced"))
            .or_else(|| self.profiles.first())
            .map(|p| p.name.clone())
            .unwrap_or_else(default_profile_name);
        Ok(removed)
    }

    /// Inserts or updates an imported profile (e.g., `"Alienfan"`).
    pub fn upsert_imported_profile(&mut self, mut profile: FanProfileData) -> String {
        profile.builtin = false;
        let final_name = profile.name.clone();
        if let Some(existing) = self
            .profiles
            .iter_mut()
            .find(|p| !p.builtin && p.name.eq_ignore_ascii_case(&final_name))
        {
            *existing = profile;
        } else {
            self.profiles.push(profile);
        }
        self.active_profile = final_name.clone();
        self.active = true;
        final_name
    }

    /// Bounds-checks all persisted fan curves, hysteresis, delays, and strings.
    pub fn sanitize(&mut self) {
        self.active_profile = cap_trimmed_str(&self.active_profile, 48);
        self.calibrated_max_rpms.truncate(8);
        self.profiles.truncate(32);
        for prof in &mut self.profiles {
            prof.name = cap_trimmed_str(&prof.name, 48);
            prof.hysteresis_c = prof.hysteresis_c.min(15);
            prof.response_delay_ms = prof.response_delay_ms.min(10_000);
            prof.fans.truncate(8);
            for fan in &mut prof.fans {
                fan.fan_index = fan.fan_index.min(7);
                fan.name = cap_trimmed_str(&fan.name, 48);
                fan.max_boost = fan.max_boost.min(100);
                if let Some(ref mut ov) = fan.manual_override {
                    *ov = (*ov).min(100);
                }
                fan.curves.truncate(16);
                for curve in &mut fan.curves {
                    curve.sensor_label = cap_trimmed_str(&curve.sensor_label, 48);
                    curve.points.truncate(16);
                    for pt in &mut curve.points {
                        pt.temp_c = pt.temp_c.min(100);
                        pt.boost_pct = pt.boost_pct.min(100);
                    }
                    curve.points.sort_by_key(|p| (p.temp_c, p.boost_pct));
                    curve.points.dedup_by_key(|p| p.temp_c);
                    if curve.points.is_empty() {
                        curve.points = vec![CurvePoint::new(0, 20), CurvePoint::new(100, 100)];
                    }
                }
            }
        }
        self.ensure_builtins();
    }
}

/// Decodes Alienfan's binary curve format (`[temp_c, boost_pct]` byte pairs).
pub fn decode_alienfan_curve_bytes(bytes: &[u8]) -> Vec<CurvePoint> {
    bytes
        .as_chunks::<2>()
        .0
        .iter()
        .map(|pair| CurvePoint::new(pair[0], pair[1]))
        .collect()
}

/// Decodes Alienfan's `Boost-<idx>` 3-byte format (`[max_boost, rpm_lo, rpm_hi]`).
pub fn decode_alienfan_boost_bytes(bytes: &[u8]) -> Option<(u8, u16)> {
    if bytes.len() < 3 {
        return None;
    }
    let max_boost = bytes[0].min(100);
    let max_rpm = u16::from_le_bytes([bytes[1], bytes[2]]);
    Some((max_boost, max_rpm))
}

/// Parses Alienfan sensor registry value names like `"Fan-0-257"` -> `(0, 257)`.
pub fn parse_alienfan_sensor_key(name: &str) -> Option<(usize, u32)> {
    let rest = name.strip_prefix("Fan-")?;
    let (fan_s, sensor_s) = rest.split_once('-')?;
    let fan_idx = fan_s.parse::<usize>().ok()?;
    let sensor_id = sensor_s.parse::<u32>().ok()?;
    Some((fan_idx, sensor_id))
}

#[cfg(windows)]
pub fn import_alienfan_from_registry() -> Result<(FanProfileData, u32), String> {
    use std::ffi::OsString;
    use std::os::windows::ffi::OsStringExt;

    unsafe fn open_hkcu_subkey(subkey: &str) -> Result<HKEY, String> {
        let wide: Vec<u16> = subkey.encode_utf16().chain(std::iter::once(0)).collect();
        let mut hkey = HKEY::default();
        let status = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                PCWSTR(wide.as_ptr()),
                Some(0),
                KEY_READ,
                &mut hkey,
            )
        };
        if status != ERROR_SUCCESS {
            return Err(format!(
                "Could not open HKCU\\{subkey} (Win32 error {})",
                status.0
            ));
        }
        Ok(hkey)
    }

    unsafe fn enum_values(hkey: HKEY) -> Vec<(String, u32, Vec<u8>)> {
        let mut out = Vec::new();
        let mut idx = 0u32;
        loop {
            let mut name_buf = [0u16; 256];
            let mut name_len = name_buf.len() as u32;
            let mut val_type = 0u32;
            let mut data_buf = vec![0u8; 512];
            let mut data_len = data_buf.len() as u32;
            let status = unsafe {
                RegEnumValueW(
                    hkey,
                    idx,
                    Some(windows::core::PWSTR(name_buf.as_mut_ptr())),
                    &mut name_len,
                    None,
                    Some(&mut val_type),
                    Some(data_buf.as_mut_ptr()),
                    Some(&mut data_len),
                )
            };
            if status == ERROR_NO_MORE_ITEMS {
                break;
            }
            if status == ERROR_SUCCESS {
                let name = OsString::from_wide(&name_buf[..name_len as usize])
                    .to_string_lossy()
                    .into_owned();
                data_buf.truncate(data_len as usize);
                out.push((name, val_type, data_buf));
            }
            idx += 1;
        }
        out
    }

    let root_key = unsafe { open_hkcu_subkey("SOFTWARE\\Alienfan")? };
    let root_vals = unsafe { enum_values(root_key) };
    unsafe {
        let _ = RegCloseKey(root_key);
    }

    let mut last_power_stage = 0u32;
    let mut boosts: BTreeMap<usize, (u8, u16)> = BTreeMap::new();

    for (name, ty, data) in &root_vals {
        if name == "LastPowerStage" && *ty == REG_DWORD.0 && data.len() >= 4 {
            last_power_stage = u32::from_le_bytes([data[0], data[1], data[2], data[3]]);
        } else if let Some(idx_str) = name.strip_prefix("Boost-")
            && *ty == REG_BINARY.0
            && let Ok(fan_idx) = idx_str.parse::<usize>()
            && let Some(parsed) = decode_alienfan_boost_bytes(data)
        {
            boosts.insert(fan_idx, parsed);
        }
    }

    let sensors_key = unsafe { open_hkcu_subkey("SOFTWARE\\Alienfan\\Sensors")? };
    let sensor_vals = unsafe { enum_values(sensors_key) };
    unsafe {
        let _ = RegCloseKey(sensors_key);
    }

    let mut per_fan: BTreeMap<usize, Vec<FanSensorCurve>> = BTreeMap::new();
    for (name, ty, data) in sensor_vals {
        if ty == REG_BINARY.0
            && let Some((fan_idx, sensor_id)) = parse_alienfan_sensor_key(&name)
        {
            let points = decode_alienfan_curve_bytes(&data);
            if !points.is_empty() {
                per_fan.entry(fan_idx).or_default().push(FanSensorCurve {
                    sensor_id,
                    sensor_label: sensor_display_name(sensor_id),
                    enabled: true,
                    points,
                });
            }
        }
    }

    if per_fan.is_empty() {
        return Err(
            "No binary fan curves found under HKCU\\SOFTWARE\\Alienfan\\Sensors".to_string(),
        );
    }

    let mut fans = Vec::new();
    for (fan_idx, mut curves) in per_fan {
        curves.sort_by_key(|c| c.sensor_id);
        let (max_boost, expected_max_rpm) = boosts.get(&fan_idx).copied().unwrap_or((100, 0));
        let linked_sensor_id = curves.first().map(|c| c.sensor_id).unwrap_or(257);
        let name = if fan_idx == 0 {
            "Fan 0 (Top / CPU)".to_string()
        } else if fan_idx == 1 {
            "Fan 1 (Front / Chassis)".to_string()
        } else {
            format!("Fan {fan_idx}")
        };

        fans.push(FanChannelConfig {
            fan_index: fan_idx,
            name,
            max_boost,
            expected_max_rpm,
            manual_override: None,
            linked_sensor_id,
            curves,
        });
    }

    Ok((
        FanProfileData {
            name: "Alienfan".to_string(),
            builtin: false,
            kind: FanProfileKind::Curve,
            hysteresis_c: 3,
            response_delay_ms: 1500,
            fans,
        },
        last_power_stage,
    ))
}

#[cfg(not(windows))]
pub fn import_alienfan_from_registry() -> Result<(FanProfileData, u32), String> {
    Err("Alienfan registry import is only supported on Windows".to_string())
}

/// Linearly interpolates a `[temp_c, boost_pct]` curve at `temp_c`.
pub fn evaluate_curve(points: &[CurvePoint], temp_c: i32) -> u8 {
    if points.is_empty() {
        return 0;
    }
    let t = temp_c as f32;
    if t <= points[0].temp_c as f32 {
        return points[0].boost_pct.min(100);
    }

    for win in points.windows(2) {
        let p0 = win[0];
        let p1 = win[1];
        let x0 = p0.temp_c as f32;
        let x1 = p1.temp_c as f32;
        if (x0..=x1).contains(&t) {
            if (x1 - x0).abs() < f32::EPSILON {
                return p0.boost_pct.max(p1.boost_pct).min(100);
            }
            let frac = (t - x0) / (x1 - x0);
            let boost = p0.boost_pct as f32 + frac * (p1.boost_pct as f32 - p0.boost_pct as f32);
            return boost.round().clamp(0.0, 100.0) as u8;
        }
    }

    points.last().map(|p| p.boost_pct.min(100)).unwrap_or(0)
}

#[derive(Debug, Clone, Default)]
pub struct FanSmoothingState {
    pub latched_temp: Option<i32>,
    pub pending_direction: i8, // +1 rising, -1 falling, 0 stable
    pub pending_since: Option<Instant>,
}

impl FanSmoothingState {
    /// Applies hysteresis (°C) and sustained response delay (ms) before updating latched temperature.
    pub fn update(
        &mut self,
        raw_temp: i32,
        hysteresis_c: u8,
        response_delay_ms: u32,
        now: Instant,
    ) -> i32 {
        let Some(latched) = self.latched_temp else {
            self.latched_temp = Some(raw_temp);
            self.pending_direction = 0;
            self.pending_since = None;
            return raw_temp;
        };

        // Emergency thermal bypass above 88C responds immediately.
        if raw_temp >= 88 && raw_temp > latched {
            self.latched_temp = Some(raw_temp);
            self.pending_direction = 0;
            self.pending_since = None;
            return raw_temp;
        }

        let desired_dir = if raw_temp > latched {
            1i8
        } else if latched - raw_temp >= hysteresis_c as i32 {
            -1i8
        } else {
            0i8
        };

        if desired_dir == 0 {
            self.pending_direction = 0;
            self.pending_since = None;
            return latched;
        }

        if response_delay_ms == 0 {
            self.latched_temp = Some(raw_temp);
            self.pending_direction = 0;
            self.pending_since = None;
            return raw_temp;
        }

        if self.pending_direction != desired_dir {
            self.pending_direction = desired_dir;
            self.pending_since = Some(now);
            return latched;
        }

        if let Some(since) = self.pending_since
            && now.duration_since(since) >= Duration::from_millis(response_delay_ms as u64)
        {
            self.latched_temp = Some(raw_temp);
            self.pending_direction = 0;
            self.pending_since = None;
            return raw_temp;
        }

        latched
    }

    pub fn reset(&mut self) {
        self.latched_temp = None;
        self.pending_direction = 0;
        self.pending_since = None;
    }
}

/// Computes raw (unsmoothed) target boost % and driving sensor temp for `fan_idx`.
pub fn evaluate_fan_target_boost_with_smoothing(
    cfg: &FanConfig,
    fan_idx: usize,
    sensor_temps: &[(u32, i32)],
    smoothing: Option<&mut FanSmoothingState>,
    now: Instant,
) -> u8 {
    if !cfg.active {
        if let Some(s) = smoothing {
            s.reset();
        }
        return 0;
    }

    let Some(profile) = cfg.active_profile_ref() else {
        return 0;
    };

    let fan_cfg = profile.fans.get(fan_idx);
    let max_boost = fan_cfg.map(|f| f.max_boost.min(100)).unwrap_or(100);

    // Per-fan manual override takes priority if enabled
    if let Some(manual_pct) = fan_cfg.and_then(|f| f.manual_override) {
        return manual_pct.min(max_boost);
    }

    if profile.kind == FanProfileKind::MaxCool {
        return max_boost;
    }

    let max_temp = sensor_temps.iter().map(|&(_, t)| t).max().unwrap_or(40);
    let Some(fc) = fan_cfg else {
        let eval_t = if let Some(s) = smoothing {
            s.update(
                max_temp,
                profile.hysteresis_c,
                profile.response_delay_ms,
                now,
            )
        } else {
            max_temp
        };
        return evaluate_curve(&default_fan_profiles()[1].fans[0].curves[0].points, eval_t)
            .min(max_boost);
    };

    // Multi-sensor Alienfan curves vs single linked sensor curve
    let enabled_curves: Vec<&FanSensorCurve> = fc
        .curves
        .iter()
        .filter(|c| c.enabled && !c.points.is_empty())
        .collect();

    if enabled_curves.len() > 1 {
        let mut best_boost = 0u8;
        let mut best_temp = max_temp;
        for c in &enabled_curves {
            let t = sensor_temps
                .iter()
                .find(|&&(id, _)| id == c.sensor_id)
                .map(|&(_, temp)| temp)
                .unwrap_or(max_temp);
            let b = evaluate_curve(&c.points, t);
            if b >= best_boost {
                best_boost = b;
                best_temp = t;
            }
        }
        let smoothed_t = if let Some(s) = smoothing {
            s.update(
                best_temp,
                profile.hysteresis_c,
                profile.response_delay_ms,
                now,
            )
        } else {
            best_temp
        };
        if smoothed_t != best_temp {
            let mut re_eval = 0u8;
            for c in &enabled_curves {
                re_eval = re_eval.max(evaluate_curve(&c.points, smoothed_t));
            }
            return re_eval.min(max_boost);
        }
        return best_boost.min(max_boost);
    }

    let primary_curve = enabled_curves
        .first()
        .copied()
        .or_else(|| fc.curves.first());

    let raw_t = sensor_temps
        .iter()
        .find(|&&(id, _)| id == fc.linked_sensor_id)
        .or_else(|| {
            primary_curve.and_then(|c| sensor_temps.iter().find(|&&(id, _)| id == c.sensor_id))
        })
        .map(|&(_, t)| t)
        .unwrap_or(max_temp);

    let eval_t = if let Some(s) = smoothing {
        s.update(raw_t, profile.hysteresis_c, profile.response_delay_ms, now)
    } else {
        raw_t
    };

    primary_curve
        .map(|c| evaluate_curve(&c.points, eval_t))
        .unwrap_or(0)
        .min(max_boost)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SensorReading {
    pub sensor_id: u32,
    pub name: String,
    pub temp_c: i32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanReading {
    pub fan_index: usize,
    pub fan_id: u32,
    pub name: String,
    pub rpm: u32,
    pub max_rpm: u32,
    pub current_boost: u8,
    pub target_boost: u8,
    pub testing_100: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FanStatus {
    Connecting,
    Connected,
    SafetyAutoFallback(String),
    Unavailable(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SystemIdentity {
    pub manufacturer: String,
    pub model: String,
    pub is_verified: bool,
    pub status_badge: &'static str,
    pub acpi_wmi_ready: bool,
}

impl Default for SystemIdentity {
    fn default() -> Self {
        Self {
            manufacturer: "Alienware".to_string(),
            model: "Detecting Model...".to_string(),
            is_verified: false,
            status_badge: "Detecting",
            acpi_wmi_ready: false,
        }
    }
}

pub fn classify_system_identity(
    manufacturer: &str,
    model: &str,
    acpi_wmi_ready: bool,
) -> SystemIdentity {
    let mfg = manufacturer.trim();
    let mdl = model.trim();
    let upper = mdl.to_ascii_uppercase();
    if mdl.is_empty() {
        return SystemIdentity {
            manufacturer: if mfg.is_empty() {
                "Alienware".to_string()
            } else {
                mfg.to_string()
            },
            model: "Compatible Desktop".to_string(),
            is_verified: false,
            status_badge: "Fallback",
            acpi_wmi_ready,
        };
    }
    let is_verified = upper.contains("AURORA R12");
    let status_badge = if is_verified {
        "Verified"
    } else if upper.contains("AURORA")
        || upper.contains("ALIENWARE")
        || upper.contains("AREA-51")
        || upper.contains("G5")
        || upper.contains("G15")
        || mfg.to_ascii_uppercase().contains("ALIENWARE")
        || mfg.to_ascii_uppercase().contains("DELL")
    {
        "Detected"
    } else {
        "Fallback"
    };
    SystemIdentity {
        manufacturer: if mfg.is_empty() {
            "Alienware".to_string()
        } else {
            mfg.to_string()
        },
        model: mdl.to_string(),
        is_verified,
        status_badge,
        acpi_wmi_ready,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FanControlCapability {
    #[default]
    ManualZero,
    LevelTwo,
    AutoOnly,
}

impl FanControlCapability {
    pub fn label(self) -> &'static str {
        match self {
            Self::ManualZero => "Manual (0x00)",
            Self::LevelTwo => "Level 2 Override",
            Self::AutoOnly => "Auto-Only (BIOS)",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FanCapabilities {
    pub wmi_interface: String,
    pub control_mode: FanControlCapability,
    pub supports_manual_boost: bool,
    pub supports_per_channel_test: bool,
    pub power_level_count: usize,
}

impl Default for FanCapabilities {
    fn default() -> Self {
        Self {
            wmi_interface: "None".to_string(),
            control_mode: FanControlCapability::AutoOnly,
            supports_manual_boost: false,
            supports_per_channel_test: false,
            power_level_count: 0,
        }
    }
}

pub fn detect_wmi_interface_tag(instance_path: &str, class_name: &str) -> String {
    let combined = format!(
        "{} {}",
        instance_path.to_ascii_uppercase(),
        class_name.to_ascii_uppercase()
    );
    for tag in ["AMW1", "AMWW", "AMW3", "WMI2"] {
        if combined.contains(tag) {
            return tag.to_string();
        }
    }
    if class_name.eq_ignore_ascii_case("AWCCWmiMethodFunction") {
        "AMWW".to_string()
    } else {
        "WMI".to_string()
    }
}

pub fn classify_fan_capabilities(
    wmi_interface: &str,
    fan_count: usize,
    power_modes: &[u32],
    manual_zero_ok: bool,
) -> FanCapabilities {
    let (control_mode, supports_manual_boost, supports_per_channel_test) = if fan_count == 0 {
        (FanControlCapability::AutoOnly, false, false)
    } else if manual_zero_ok || power_modes.contains(&0) {
        (FanControlCapability::ManualZero, true, true)
    } else if power_modes.contains(&2) || power_modes.contains(&0xA2) || power_modes.contains(&0xAB)
    {
        (FanControlCapability::LevelTwo, true, true)
    } else if power_modes.iter().any(|&m| matches!(m, 0xA0..=0xAF)) {
        (FanControlCapability::ManualZero, true, true)
    } else {
        (FanControlCapability::AutoOnly, false, false)
    };

    FanCapabilities {
        wmi_interface: wmi_interface.to_string(),
        control_mode,
        supports_manual_boost,
        supports_per_channel_test,
        power_level_count: power_modes.len(),
    }
}

#[derive(Debug, Clone)]
pub struct FanTelemetry {
    pub status: FanStatus,
    pub system_identity: SystemIdentity,
    pub capabilities: FanCapabilities,
    pub sensors: Vec<SensorReading>,
    pub fans: Vec<FanReading>,
    pub power_modes: Vec<u32>,
    pub active_power_mode: Option<u32>,
    pub raw_debug: String,
    pub calibrating: bool,
    pub calibration_result: Option<Vec<u32>>,
}

impl Default for FanTelemetry {
    fn default() -> Self {
        Self {
            status: FanStatus::Connecting,
            system_identity: SystemIdentity::default(),
            capabilities: FanCapabilities::default(),
            sensors: Vec::new(),
            fans: Vec::new(),
            power_modes: Vec::new(),
            active_power_mode: None,
            raw_debug: String::new(),
            calibrating: false,
            calibration_result: None,
        }
    }
}

#[cfg(windows)]
pub mod wmi_backend {
    use super::*;
    use std::ffi::c_void;

    struct ComScope {
        uninit: bool,
    }

    impl ComScope {
        fn init() -> Result<Self, String> {
            let hr = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
            let uninit = if hr.is_ok() {
                true
            } else if hr == RPC_E_CHANGED_MODE {
                false
            } else {
                return Err(format!("COM initialization failed: 0x{:08X}", hr.0 as u32));
            };

            let _ = unsafe {
                CoInitializeSecurity(
                    None,
                    -1,
                    None,
                    None,
                    RPC_C_AUTHN_LEVEL_DEFAULT,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None,
                    EOAC_NONE,
                    None,
                )
            };

            Ok(Self { uninit })
        }
    }

    impl Drop for ComScope {
        fn drop(&mut self) {
            if self.uninit {
                unsafe { CoUninitialize() };
            }
        }
    }

    fn make_u32_variant(val: u32) -> VARIANT {
        let mut var = VARIANT::default();
        unsafe {
            let inner = &mut *var.Anonymous.Anonymous;
            inner.vt = VT_I4;
            inner.Anonymous.lVal = val as i32;
        }
        var
    }

    fn extract_u32_variant(var: &mut VARIANT) -> Option<u32> {
        let out = unsafe {
            let inner = &*var.Anonymous.Anonymous;
            if inner.vt == VT_I4 {
                Some(inner.Anonymous.lVal as u32)
            } else if inner.vt == VT_UI4 {
                Some(inner.Anonymous.ulVal)
            } else {
                None
            }
        };
        let _ = unsafe { VariantClear(var) };
        out
    }

    fn extract_bstr_variant(var: &mut VARIANT) -> Option<String> {
        let out = unsafe {
            let inner = &*var.Anonymous.Anonymous;
            if inner.vt == VT_BSTR {
                Some(inner.Anonymous.bstrVal.to_string())
            } else {
                None
            }
        };
        let _ = unsafe { VariantClear(var) };
        out
    }

    fn to_pcwstr(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    pub struct AwccWmiClient {
        _com: ComScope,
        services: IWbemServices,
        class_def: IWbemClassObject,
        instance_path: BSTR,
        pub sys_desc: u32,
        pub fan_ids: Vec<u32>,
        pub max_rpms: Vec<u32>,
        pub sensor_ids: Vec<u32>,
        pub power_modes: Vec<u32>,
        pub boot_power_mode: Option<u32>,
        pub capabilities: FanCapabilities,
    }

    impl AwccWmiClient {
        pub fn connect() -> Result<Self, String> {
            let com = ComScope::init()?;
            let locator: IWbemLocator =
                unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) }
                    .map_err(|e| format!("Failed to create WbemLocator: {e}"))?;

            let ns = BSTR::from("root\\WMI");
            let empty = BSTR::new();
            let services =
                unsafe { locator.ConnectServer(&ns, &empty, &empty, &empty, 0, &empty, None) }
                    .map_err(|e| format!("Failed to connect to root\\WMI: {e}"))?;

            const RPC_C_AUTHN_WINNT: u32 = 10;
            const RPC_C_AUTHZ_NONE: u32 = 0;
            unsafe {
                CoSetProxyBlanket(
                    &services,
                    RPC_C_AUTHN_WINNT,
                    RPC_C_AUTHZ_NONE,
                    PCWSTR::null(),
                    RPC_C_AUTHN_LEVEL_CALL,
                    RPC_C_IMP_LEVEL_IMPERSONATE,
                    None::<*const c_void>,
                    EOAC_NONE,
                )
            }
            .map_err(|e| format!("Failed to set WMI proxy blanket: {e}"))?;

            let mut found: Option<(String, IWbemClassObject, String)> = None;
            let mut last_err = String::new();
            for candidate in ["AWCCWmiMethodFunction", "AMWW", "AMW1", "AMW3", "WMI2"] {
                let cls_bstr = BSTR::from(candidate);
                let Ok(enumerator) = (unsafe {
                    services.CreateInstanceEnum(
                        &cls_bstr,
                        WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                        None,
                    )
                }) else {
                    continue;
                };
                let mut objs: [Option<IWbemClassObject>; 1] = [None];
                let mut returned = 0u32;
                let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
                if hr.is_err() || returned == 0 {
                    last_err = format!(
                        "AWCCWmiMethodFunction access denied or missing (HRESULT 0x{:08X}). Run as Administrator.",
                        hr.0 as u32
                    );
                    continue;
                }
                if let Some(inst) = objs[0].take() {
                    found = Some((candidate.to_string(), inst, String::new()));
                    break;
                }
            }
            let (cls_matched, inst, _) = found.ok_or_else(|| {
                if last_err.is_empty() {
                    "No compatible Dell/Alienware thermal WMI interface found (AMWW/AMW1/AMW3/WMI2).".to_string()
                } else {
                    last_err
                }
            })?;
            let cls_name = BSTR::from(cls_matched.as_str());

            let prop_path = to_pcwstr("__PATH");
            let mut path_var = VARIANT::default();
            unsafe { inst.Get(PCWSTR(prop_path.as_ptr()), 0, &mut path_var, None, None) }
                .map_err(|e| format!("Failed to read AWCC WMI __PATH: {e}"))?;
            let path_str = extract_bstr_variant(&mut path_var)
                .ok_or_else(|| "AWCC WMI __PATH was not a string".to_string())?;
            let wmi_tag = detect_wmi_interface_tag(&path_str, &cls_matched);

            let mut class_def: Option<IWbemClassObject> = None;
            unsafe {
                services.GetObject(
                    &cls_name,
                    Default::default(),
                    None,
                    Some(&mut class_def),
                    None,
                )
            }
            .map_err(|e| format!("Failed to get AWCCWmiMethodFunction class definition: {e}"))?;
            let class_def = class_def
                .ok_or_else(|| "AWCCWmiMethodFunction class object was null".to_string())?;

            let mut client = Self {
                _com: com,
                services,
                class_def,
                instance_path: BSTR::from(path_str),
                sys_desc: 0,
                fan_ids: Vec::new(),
                max_rpms: Vec::new(),
                sensor_ids: Vec::new(),
                power_modes: Vec::new(),
                boot_power_mode: None,
                capabilities: FanCapabilities::default(),
            };
            client.enumerate_resources()?;
            client.boot_power_mode = client.thermal_info(THERMAL_OP_GET_POWER, 0).ok();
            let manual_zero_ok = client.boot_power_mode == Some(0)
                || client.power_modes.contains(&0)
                || (wmi_tag == "AMWW"
                    && client.power_modes.iter().any(|&m| matches!(m, 0xA0..=0xAF)));
            client.capabilities = classify_fan_capabilities(
                &wmi_tag,
                client.fan_ids.len(),
                &client.power_modes,
                manual_zero_ok,
            );
            Ok(client)
        }

        fn call_method(&self, method_name: &str, arg2: u32) -> Result<u32, String> {
            let m_wide = to_pcwstr(method_name);
            let mut in_sig: Option<IWbemClassObject> = None;
            unsafe {
                self.class_def.GetMethod(
                    PCWSTR(m_wide.as_ptr()),
                    0,
                    &mut in_sig,
                    std::ptr::null_mut(),
                )
            }
            .map_err(|e| format!("GetMethod({method_name}) failed: {e}"))?;
            let in_sig = in_sig.ok_or_else(|| format!("Missing in-signature for {method_name}"))?;

            let in_inst = unsafe { in_sig.SpawnInstance(0) }
                .map_err(|e| format!("SpawnInstance({method_name}) failed: {e}"))?;

            let arg_name = to_pcwstr("arg2");
            let mut in_var = make_u32_variant(arg2);
            let put_res = unsafe { in_inst.Put(PCWSTR(arg_name.as_ptr()), 0, &in_var, 0) };
            let _ = unsafe { VariantClear(&mut in_var) };
            put_res.map_err(|e| format!("Put(arg2) on {method_name} failed: {e}"))?;

            let mut out_inst: Option<IWbemClassObject> = None;
            let m_bstr = BSTR::from(method_name);
            unsafe {
                self.services.ExecMethod(
                    &self.instance_path,
                    &m_bstr,
                    Default::default(),
                    None,
                    &in_inst,
                    Some(&mut out_inst),
                    None,
                )
            }
            .map_err(|e| format!("ExecMethod({method_name}) failed: {e}"))?;

            let out_inst =
                out_inst.ok_or_else(|| format!("ExecMethod({method_name}) returned no output"))?;
            let ret_name = to_pcwstr("argr");
            let mut ret_var = VARIANT::default();
            unsafe { out_inst.Get(PCWSTR(ret_name.as_ptr()), 0, &mut ret_var, None, None) }
                .map_err(|e| format!("Get(argr) on {method_name} failed: {e}"))?;

            let val = extract_u32_variant(&mut ret_var)
                .ok_or_else(|| format!("argr on {method_name} was not an integer"))?;
            if val == u32::MAX {
                return Err(format!(
                    "{method_name}(0x{arg2:08X}) -> BIOS error 0xFFFFFFFF"
                ));
            }
            Ok(val)
        }

        pub fn thermal_info(&self, op: u32, id: u32) -> Result<u32, String> {
            self.call_method("Thermal_Information", (id << 8) | (op & 0xFF))
        }

        pub fn thermal_control(&self, op: u32, id: u32, val: u32) -> Result<u32, String> {
            self.call_method(
                "Thermal_Control",
                ((val & 0xFF) << 16) | ((id & 0xFF) << 8) | (op & 0xFF),
            )
        }

        fn enumerate_resources(&mut self) -> Result<(), String> {
            let desc = self.thermal_info(THERMAL_OP_SYS_DESC, 0)?;
            self.sys_desc = desc;
            let fan_count = (desc & 0xFF) as usize;
            let sensor_count = ((desc >> 8) & 0xFF) as usize;
            let unknown_count = ((desc >> 16) & 0xFF) as usize;
            let power_count = ((desc >> 24) & 0xFF) as usize;

            let mut idx = 0u32;
            for _ in 0..fan_count {
                if let Ok(fid) = self.thermal_info(THERMAL_OP_GET_ID, idx) {
                    let max_rpm = self.thermal_info(THERMAL_OP_GET_MAX_RPM, fid).unwrap_or(0);
                    self.fan_ids.push(fid);
                    self.max_rpms.push(max_rpm);
                }
                idx += 1;
            }
            for _ in 0..sensor_count {
                if let Ok(sid) = self.thermal_info(THERMAL_OP_GET_ID, idx) {
                    self.sensor_ids.push(sid);
                }
                idx += 1;
            }
            idx += unknown_count as u32;
            for _ in 0..power_count {
                if let Ok(pid) = self.thermal_info(THERMAL_OP_GET_ID, idx) {
                    self.power_modes.push(pid);
                }
                idx += 1;
            }

            if self.fan_ids.is_empty() && self.sensor_ids.is_empty() {
                return Err("AWCC WMI returned zero fans and sensors".to_string());
            }
            Ok(())
        }
    }

    type WmiPollTuple = (Vec<SensorReading>, Vec<(u32, u32, u8)>, Option<u32>, String);

    impl AwccWmiClient {
        pub fn poll_telemetry(&self) -> Result<WmiPollTuple, String> {
            let mut sensors = Vec::with_capacity(self.sensor_ids.len());
            let mut raw_parts = vec![format!("desc=0x{:08X}", self.sys_desc)];

            for &sid in &self.sensor_ids {
                let raw = self.thermal_info(THERMAL_OP_GET_TEMP, sid)?;
                let temp_c = (raw & 0xFF) as i32;
                sensors.push(SensorReading {
                    sensor_id: sid,
                    name: sensor_display_name(sid),
                    temp_c,
                });
            }

            let mut fans = Vec::with_capacity(self.fan_ids.len());
            for (idx, &fid) in self.fan_ids.iter().enumerate() {
                let rpm_res = self.thermal_info(THERMAL_OP_GET_RPM, fid);
                let boost_res = self.thermal_info(THERMAL_OP_GET_BOOST, fid);
                let max_rpm = self.max_rpms.get(idx).copied().unwrap_or(0);
                let rpm = rpm_res.as_ref().copied().unwrap_or(0);
                let boost = boost_res
                    .as_ref()
                    .map(|&b| (b & 0xFF).min(100) as u8)
                    .unwrap_or(0);
                raw_parts.push(format!(
                    "F{idx}(id=0x{fid:02X},rpm={},max={max_rpm},b={boost}%{})",
                    rpm,
                    if rpm_res.is_err() { ",rpm_err" } else { "" }
                ));
                fans.push((rpm, max_rpm, boost));
            }

            let active_power = self.thermal_info(THERMAL_OP_GET_POWER, 0).ok();
            raw_parts.push(format!(
                "pwr={}",
                active_power
                    .map(|p| format!("0x{p:02X}"))
                    .unwrap_or_else(|| "?".to_string())
            ));
            Ok((sensors, fans, active_power, raw_parts.join(" | ")))
        }

        pub fn enter_manual_mode(&self) -> Result<u32, String> {
            // Systems with Auto-Only thermal tables cannot override fan boost percentages.
            if self.capabilities.control_mode == FanControlCapability::AutoOnly {
                return Err("BIOS reported Auto-Only thermal interface.".to_string());
            }

            let cur = self.thermal_info(THERMAL_OP_GET_POWER, 0).ok();
            if self.capabilities.control_mode == FanControlCapability::LevelTwo {
                let target_code = [2u32, 0xA2, 0xAB]
                    .into_iter()
                    .find(|c| self.power_modes.contains(c))
                    .unwrap_or(2);
                if cur == Some(target_code) {
                    return Ok(target_code);
                }
                self.set_power_mode(target_code)?;
                thread::sleep(Duration::from_millis(40));
                return Ok(target_code);
            }

            // Standard ManualZero (0x00) with Level 2 / G-Mode (0xAB / 2) fallback.
            if cur == Some(0) {
                return Ok(0);
            }
            match self.set_power_mode(0) {
                Ok(()) => {
                    thread::sleep(Duration::from_millis(40));
                    let verified = self.thermal_info(THERMAL_OP_GET_POWER, 0).ok();
                    if verified != Some(0) {
                        for fallback in [0xABu32, 2, 0xA2] {
                            if self.power_modes.contains(&fallback)
                                && self.set_power_mode(fallback).is_ok()
                            {
                                thread::sleep(Duration::from_millis(40));
                                return Ok(fallback);
                            }
                        }
                    }
                    Ok(verified.unwrap_or(0))
                }
                Err(err) => {
                    for fallback in [0xABu32, 2, 0xA2] {
                        if self.power_modes.contains(&fallback)
                            && self.set_power_mode(fallback).is_ok()
                        {
                            thread::sleep(Duration::from_millis(40));
                            return Ok(fallback);
                        }
                    }
                    Err(err)
                }
            }
        }

        pub fn unlock_manual_control(&self) {
            let _ = self.enter_manual_mode();
        }

        pub fn set_fan_boost(&self, fan_id: u32, boost_pct: u8) -> Result<(), String> {
            self.thermal_control(CONTROL_OP_SET_BOOST, fan_id, boost_pct.min(100) as u32)?;
            Ok(())
        }

        pub fn set_power_mode(&self, power_id: u32) -> Result<(), String> {
            self.thermal_control(CONTROL_OP_SET_POWER, power_id, 0)?;
            Ok(())
        }

        pub fn reset_all_to_bios_auto(&self) {
            for &fid in &self.fan_ids {
                let _ = self.set_fan_boost(fid, 0);
            }
            if let Some(auto_mode) = self
                .power_modes
                .iter()
                .copied()
                .find(|&m| m == 0xA0)
                .or_else(|| self.boot_power_mode.filter(|&m| m != 0))
            {
                let _ = self.set_power_mode(auto_mode);
            }
        }
    }

    pub fn query_computer_system() -> (String, String) {
        let Ok(_com) = ComScope::init() else {
            return (String::new(), String::new());
        };
        let Ok(locator): Result<IWbemLocator, _> =
            (unsafe { CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER) })
        else {
            return (String::new(), String::new());
        };
        let ns = BSTR::from("root\\CIMV2");
        let empty = BSTR::new();
        let Ok(services) =
            (unsafe { locator.ConnectServer(&ns, &empty, &empty, &empty, 0, &empty, None) })
        else {
            return (String::new(), String::new());
        };
        const RPC_C_AUTHN_WINNT: u32 = 10;
        const RPC_C_AUTHZ_NONE: u32 = 0;
        let _ = unsafe {
            CoSetProxyBlanket(
                &services,
                RPC_C_AUTHN_WINNT,
                RPC_C_AUTHZ_NONE,
                PCWSTR::null(),
                RPC_C_AUTHN_LEVEL_CALL,
                RPC_C_IMP_LEVEL_IMPERSONATE,
                None::<*const c_void>,
                EOAC_NONE,
            )
        };
        let cls = BSTR::from("Win32_ComputerSystem");
        let Ok(enumerator) = (unsafe {
            services.CreateInstanceEnum(
                &cls,
                WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY,
                None,
            )
        }) else {
            return (String::new(), String::new());
        };
        let mut objs: [Option<IWbemClassObject>; 1] = [None];
        let mut returned = 0u32;
        let hr = unsafe { enumerator.Next(WBEM_INFINITE, &mut objs, &mut returned) };
        if hr.is_err() || returned == 0 {
            return (String::new(), String::new());
        }
        let Some(inst) = objs[0].take() else {
            return (String::new(), String::new());
        };
        let read_str = |name: &str| -> String {
            let wide = to_pcwstr(name);
            let mut var = VARIANT::default();
            if unsafe { inst.Get(PCWSTR(wide.as_ptr()), 0, &mut var, None, None) }.is_ok() {
                extract_bstr_variant(&mut var).unwrap_or_default()
            } else {
                String::new()
            }
        };
        (read_str("Manufacturer"), read_str("Model"))
    }
}

/// CLI `--fan-scan`: connects to WMI (requires Admin), prints sensors/fans/power modes, and exits safely.
#[cfg(windows)]
pub fn scan_wmi_fans_cli() -> Result<String, String> {
    let client = wmi_backend::AwccWmiClient::connect()?;
    let (mut sensors, fans, active_pwr, raw_debug) = client.poll_telemetry()?;
    let nvml = Nvml::init().ok();
    if let Some(gpu_sensor) = poll_nvml_gpu_temp(&nvml) {
        sensors.push(gpu_sensor);
    }
    let mut lines = Vec::new();
    lines.push(format!(
        "AWCC WMI Connected ({} • {}) ({raw_debug})",
        client.capabilities.wmi_interface,
        client.capabilities.control_mode.label()
    ));
    for s in sensors {
        lines.push(format!(
            "  Sensor ID={} (0x{:04X}) | {} | {} °C",
            s.sensor_id, s.sensor_id, s.name, s.temp_c
        ));
    }
    for (idx, (&fid, (rpm, max_rpm, boost))) in client.fan_ids.iter().zip(fans.iter()).enumerate() {
        lines.push(format!(
            "  Fan {idx}: ID={} (0x{fid:02X}) | Current={rpm} RPM | Max={max_rpm} RPM | Boost={boost}%",
            fid
        ));
    }
    lines.push(format!(
        "  Power Modes: [{}] | Active={}",
        client
            .power_modes
            .iter()
            .map(|p| format!("0x{p:02X}"))
            .collect::<Vec<_>>()
            .join(", "),
        active_pwr
            .map(|p| format!("0x{p:02X}"))
            .unwrap_or_else(|| "none".to_string())
    ));
    Ok(lines.join("\n"))
}

#[cfg(not(windows))]
pub fn scan_wmi_fans_cli() -> Result<String, String> {
    Err("WMI fan scan is only supported on Windows".to_string())
}

/// Tracks repeated WMI sensor polling / fan boost errors and triggers BIOS Auto fallback.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SensorFailureTracker {
    pub consecutive_failures: u8,
    pub max_failures: u8,
}

impl SensorFailureTracker {
    pub const fn new(max_failures: u8) -> Self {
        Self {
            consecutive_failures: 0,
            max_failures: if max_failures == 0 { 1 } else { max_failures },
        }
    }

    pub fn record_success(&mut self) {
        self.consecutive_failures = 0;
    }

    /// Increments failure count and returns `true` once BIOS Auto safety reset must trigger.
    pub fn record_failure(&mut self) -> bool {
        self.consecutive_failures = self.consecutive_failures.saturating_add(1);
        self.consecutive_failures >= self.max_failures
    }
}

#[derive(Default)]
struct SharedFanState {
    config: FanConfig,
    dirty: bool,
    pending_power_mode: Option<u32>,
    force_bios_auto: bool,
    test_fan_idx: Option<usize>,
    calibrate_requested: bool,
    suspended: bool,
    force_reopen: bool,
    stop: bool,
}

pub struct FanWorker {
    shared: Arc<(Mutex<SharedFanState>, Condvar)>,
    telemetry: Arc<Mutex<FanTelemetry>>,
    handle: Option<JoinHandle<()>>,
}

impl FanWorker {
    pub fn spawn(initial: FanConfig, on_update: Arc<dyn Fn() + Send + Sync>) -> Self {
        let shared = Arc::new((
            Mutex::new(SharedFanState {
                config: initial,
                dirty: true,
                pending_power_mode: None,
                force_bios_auto: false,
                test_fan_idx: None,
                calibrate_requested: false,
                suspended: false,
                force_reopen: false,
                stop: false,
            }),
            Condvar::new(),
        ));
        let telemetry = Arc::new(Mutex::new(FanTelemetry::default()));

        let shared_bg = Arc::clone(&shared);
        let tel_bg = Arc::clone(&telemetry);

        let handle = thread::spawn(move || {
            #[cfg(windows)]
            {
                let nvml: Option<Nvml> = Nvml::init().ok();
                let (sys_mfg, sys_model) = wmi_backend::query_computer_system();
                struct FanClientGuard(Option<wmi_backend::AwccWmiClient>);
                impl Drop for FanClientGuard {
                    fn drop(&mut self) {
                        if let Some(ref c) = self.0 {
                            c.reset_all_to_bios_auto();
                        }
                    }
                }
                let mut client_guard = FanClientGuard(None);
                let mut last_connect_try = Instant::now() - Duration::from_secs(60);
                let mut failure_tracker = SensorFailureTracker::new(MAX_CONSECUTIVE_WMI_FAILURES);
                let mut last_applied: Vec<Option<u8>> = Vec::new();
                let mut smoothers: Vec<FanSmoothingState> = Vec::new();
                let mut active_test: Option<(usize, Instant)> = None;
                let mut active_calib: Option<(Instant, Vec<u32>)> = None;

                loop {
                    let (
                        cfg,
                        dirty,
                        power_req,
                        force_auto,
                        req_test,
                        req_calib,
                        should_suspend,
                        should_reopen,
                        should_stop,
                    ) = {
                        let (lock, cvar) = &*shared_bg;
                        let mut g = lock.lock().unwrap();
                        if g.suspended && !g.stop {
                            drop(g);
                            if let Some(ref c) = client_guard.0 {
                                c.reset_all_to_bios_auto();
                            }
                            client_guard.0 = None;
                            last_applied.clear();
                            smoothers.clear();
                            active_test = None;
                            active_calib = None;
                            g = lock.lock().unwrap();
                            while g.suspended && !g.stop {
                                g = cvar.wait(g).unwrap();
                            }
                        }
                        let cfg = g.config.clone();
                        let dirty = g.dirty;
                        let power_req = g.pending_power_mode.take();
                        let force_auto = g.force_bios_auto;
                        let req_test = g.test_fan_idx.take();
                        let req_calib = g.calibrate_requested;
                        let suspended = g.suspended;
                        let reopen = g.force_reopen;
                        g.dirty = false;
                        g.force_bios_auto = false;
                        g.calibrate_requested = false;
                        g.force_reopen = false;
                        (
                            cfg, dirty, power_req, force_auto, req_test, req_calib, suspended,
                            reopen, g.stop,
                        )
                    };

                    if should_stop {
                        if let Some(c) = client_guard.0.take() {
                            c.reset_all_to_bios_auto();
                        }
                        return;
                    }

                    if should_suspend {
                        continue;
                    }
                    if should_reopen {
                        client_guard.0 = None;
                        thread::sleep(Duration::from_millis(1500));
                        last_connect_try = Instant::now() - Duration::from_secs(60);
                    }

                    let mut temp_op_ended = false;
                    let mut just_started_test = false;
                    if let Some(test_idx) = req_test {
                        if active_test.is_some_and(|(cur_idx, _)| cur_idx == test_idx) {
                            active_test = None;
                            last_applied.fill(None);
                            temp_op_ended = true;
                        } else {
                            active_test = Some((test_idx, Instant::now() + TEST_FAN_DURATION));
                            just_started_test = true;
                        }
                    }
                    if let Some((_, until)) = active_test
                        && Instant::now() >= until
                    {
                        active_test = None;
                        last_applied.fill(None);
                        temp_op_ended = true;
                    }

                    if client_guard.0.is_none()
                        && last_connect_try.elapsed() >= Duration::from_secs(5)
                    {
                        last_connect_try = Instant::now();
                        match wmi_backend::AwccWmiClient::connect() {
                            Ok(c) => {
                                let n = c.fan_ids.len().max(2);
                                last_applied = vec![None; n];
                                smoothers = vec![FanSmoothingState::default(); n];
                                client_guard.0 = Some(c);
                                failure_tracker.record_success();
                            }
                            Err(err) => {
                                let nvml_sensors = poll_nvml_gpu_temp(&nvml).into_iter().collect();
                                *tel_bg.lock().unwrap() = FanTelemetry {
                                    status: FanStatus::Unavailable(err),
                                    system_identity: classify_system_identity(
                                        &sys_mfg, &sys_model, false,
                                    ),
                                    sensors: nvml_sensors,
                                    ..Default::default()
                                };
                                on_update();
                            }
                        }
                    }

                    if let Some(ref c) = client_guard.0 {
                        let supports_manual = c.capabilities.supports_manual_boost;
                        if !supports_manual {
                            active_test = None;
                            active_calib = None;
                        }
                        if supports_manual
                            && just_started_test
                            && let Some((test_idx, _)) = active_test
                            && let Some(&fid) = c.fan_ids.get(test_idx)
                        {
                            let _ = c.enter_manual_mode();
                            let _ = c.set_fan_boost(fid, 100);
                            if let Some(slot) = last_applied.get_mut(test_idx) {
                                *slot = Some(100);
                            }
                            thread::sleep(Duration::from_millis(80));
                        }
                        if supports_manual && req_calib {
                            active_calib = Some((
                                Instant::now() + Duration::from_millis(3200),
                                vec![0u32; c.fan_ids.len()],
                            ));
                        }
                        if supports_manual && let Some(pid) = power_req {
                            let _ = c.set_power_mode(pid);
                        }
                        if force_auto && supports_manual {
                            active_test = None;
                            active_calib = None;
                            c.reset_all_to_bios_auto();
                            last_applied.fill(Some(0));
                            for s in &mut smoothers {
                                s.reset();
                            }
                        }

                        match c.poll_telemetry() {
                            Ok((mut sensors, fan_raw, active_power, raw_debug)) => {
                                if let Some(gpu_sensor) = poll_nvml_gpu_temp(&nvml) {
                                    sensors.push(gpu_sensor);
                                }
                                failure_tracker.record_success();
                                let now = Instant::now();
                                let sensor_pairs: Vec<(u32, i32)> =
                                    sensors.iter().map(|s| (s.sensor_id, s.temp_c)).collect();

                                if smoothers.len() < c.fan_ids.len() {
                                    smoothers
                                        .resize_with(c.fan_ids.len(), FanSmoothingState::default);
                                }
                                if last_applied.len() < c.fan_ids.len() {
                                    last_applied.resize(c.fan_ids.len(), None);
                                }

                                let active_profile = cfg.active_profile_ref();
                                let testing_any = active_test.is_some() || active_calib.is_some();

                                let mut completed_calib: Option<Vec<u32>> = None;
                                if let Some((until, ref mut peaks)) = active_calib {
                                    for (idx, peak) in peaks.iter_mut().enumerate() {
                                        if let Some((rpm, wmi_max, _)) = fan_raw.get(idx).copied() {
                                            *peak = (*peak).max(rpm).max(wmi_max);
                                        }
                                    }
                                    if now >= until {
                                        completed_calib = Some(peaks.clone());
                                        active_calib = None;
                                        last_applied.fill(None);
                                        temp_op_ended = true;
                                    }
                                }
                                let calibrating_now = active_calib.is_some();
                                let testing_or_calib = active_test.is_some() || calibrating_now;

                                if temp_op_ended && !testing_or_calib && supports_manual {
                                    if !cfg.active {
                                        c.reset_all_to_bios_auto();
                                        last_applied.fill(Some(0));
                                        for s in &mut smoothers {
                                            s.reset();
                                        }
                                    } else {
                                        let _ = c.enter_manual_mode();
                                        last_applied.fill(None);
                                    }
                                } else if supports_manual && (cfg.active || testing_or_calib) {
                                    c.unlock_manual_control();
                                }
                                let _ = testing_any;

                                let mut fan_readings = Vec::with_capacity(c.fan_ids.len());
                                for (idx, &fid) in c.fan_ids.iter().enumerate() {
                                    let (rpm, raw_max_rpm, cur_boost) =
                                        fan_raw.get(idx).copied().unwrap_or((0, 0, 0));
                                    let calib_max = completed_calib
                                        .as_ref()
                                        .and_then(|v| v.get(idx).copied())
                                        .or_else(|| cfg.calibrated_max_rpms.get(idx).copied())
                                        .unwrap_or(0);
                                    let max_rpm = raw_max_rpm.max(calib_max);
                                    let is_testing_this = supports_manual
                                        && (calibrating_now
                                            || active_test.is_some_and(|(ti, _)| ti == idx));
                                    let target = if !supports_manual {
                                        cur_boost
                                    } else if is_testing_this {
                                        100
                                    } else {
                                        evaluate_fan_target_boost_with_smoothing(
                                            &cfg,
                                            idx,
                                            &sensor_pairs,
                                            smoothers.get_mut(idx),
                                            now,
                                        )
                                    };

                                    if supports_manual
                                        && (cfg.active || is_testing_this)
                                        && (dirty
                                            || is_testing_this
                                            || last_applied.get(idx).copied().flatten()
                                                != Some(target))
                                    {
                                        c.unlock_manual_control();
                                        if let Err(err) = c.set_fan_boost(fid, target) {
                                            if failure_tracker.record_failure() {
                                                c.reset_all_to_bios_auto();
                                                *tel_bg.lock().unwrap() = FanTelemetry {
                                                    status: FanStatus::SafetyAutoFallback(format!(
                                                        "Write error ({err}); reset fans to BIOS Auto"
                                                    )),
                                                    system_identity: classify_system_identity(
                                                        &sys_mfg, &sys_model, true,
                                                    ),
                                                    capabilities: c.capabilities.clone(),
                                                    sensors: sensors.clone(),
                                                    fans: fan_readings.clone(),
                                                    power_modes: c.power_modes.clone(),
                                                    active_power_mode: active_power,
                                                    raw_debug: raw_debug.clone(),
                                                    calibrating: false,
                                                    calibration_result: None,
                                                };
                                                on_update();
                                                break;
                                            }
                                        } else if let Some(slot) = last_applied.get_mut(idx) {
                                            *slot = Some(target);
                                        }
                                    }

                                    let name = active_profile
                                        .and_then(|p| p.fans.get(idx))
                                        .map(|f| f.name.clone())
                                        .unwrap_or_else(|| default_fan_name(idx, fid));
                                    fan_readings.push(FanReading {
                                        fan_index: idx,
                                        fan_id: fid,
                                        name,
                                        rpm,
                                        max_rpm,
                                        current_boost: cur_boost,
                                        target_boost: target,
                                        testing_100: is_testing_this,
                                    });
                                }

                                let mut tel_guard = tel_bg.lock().unwrap();
                                let prev_calib = tel_guard.calibration_result.take();
                                *tel_guard = FanTelemetry {
                                    status: FanStatus::Connected,
                                    system_identity: classify_system_identity(
                                        &sys_mfg, &sys_model, true,
                                    ),
                                    capabilities: c.capabilities.clone(),
                                    sensors,
                                    fans: fan_readings,
                                    power_modes: c.power_modes.clone(),
                                    active_power_mode: active_power,
                                    raw_debug,
                                    calibrating: calibrating_now,
                                    calibration_result: completed_calib.or(prev_calib),
                                };
                                drop(tel_guard);
                                on_update();
                            }
                            Err(err) => {
                                if failure_tracker.record_failure() {
                                    c.reset_all_to_bios_auto();
                                    client_guard.0 = None;
                                    *tel_bg.lock().unwrap() = FanTelemetry {
                                        status: FanStatus::SafetyAutoFallback(format!(
                                            "Sensor poll failed {MAX_CONSECUTIVE_WMI_FAILURES}x ({err}); restored BIOS Auto"
                                        )),
                                        system_identity: classify_system_identity(
                                            &sys_mfg, &sys_model, false,
                                        ),
                                        ..Default::default()
                                    };
                                    on_update();
                                }
                            }
                        }
                    }

                    let (lock, cvar) = &*shared_bg;
                    let guard = lock.lock().unwrap();
                    if !guard.stop
                        && !guard.dirty
                        && guard.pending_power_mode.is_none()
                        && !guard.force_bios_auto
                        && guard.test_fan_idx.is_none()
                        && !guard.calibrate_requested
                        && !guard.suspended
                        && !guard.force_reopen
                    {
                        let wait = if active_test.is_some() || active_calib.is_some() {
                            Duration::from_millis(500)
                        } else {
                            FAN_POLL_INTERVAL
                        };
                        let _ = cvar.wait_timeout(guard, wait).unwrap();
                    }
                }
            }

            #[cfg(not(windows))]
            {
                let _ = (shared_bg, tel_bg, on_update);
            }
        });

        Self {
            shared,
            telemetry,
            handle: Some(handle),
        }
    }

    pub fn update_config(&self, cfg: &FanConfig) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.config = cfg.clone();
        g.dirty = true;
        cvar.notify_one();
    }

    pub fn test_fan_100(&self, fan_index: usize) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.test_fan_idx = Some(fan_index);
        cvar.notify_one();
    }

    pub fn calibrate_fans(&self) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.calibrate_requested = true;
        cvar.notify_one();
    }

    pub fn take_calibration_result(&self) -> Option<Vec<u32>> {
        self.telemetry.lock().unwrap().calibration_result.take()
    }

    pub fn set_power_mode(&self, power_id: u32) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.pending_power_mode = Some(power_id);
        cvar.notify_one();
    }

    pub fn reset_to_bios_auto(&self) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.force_bios_auto = true;
        cvar.notify_one();
    }

    pub fn set_suspended(&self, suspended: bool) {
        let (lock, cvar) = &*self.shared;
        let mut g = lock.lock().unwrap();
        g.suspended = suspended;
        if !suspended {
            g.force_reopen = true;
        }
        cvar.notify_one();
    }

    pub fn telemetry(&self) -> FanTelemetry {
        self.telemetry.lock().unwrap().clone()
    }

    /// Safety Guardrail: synchronously restores BIOS Auto fan boosts before process exit.
    pub fn shutdown_reset(&mut self) {
        {
            let (lock, cvar) = &*self.shared;
            let mut g = lock.lock().unwrap();
            g.stop = true;
            g.force_bios_auto = true;
            cvar.notify_one();
        }
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

impl Drop for FanWorker {
    fn drop(&mut self) {
        self.shutdown_reset();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_config_starts_on_balanced_without_legacy_custom() {
        let cfg = FanConfig::default();
        assert_eq!(cfg.active_profile, "Balanced");
        let names: Vec<&str> = cfg.profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, vec!["Quiet", "Balanced", "Performance", "Max Cool"]);
        assert!(!names.contains(&"LegacyCustom"));
    }

    #[test]
    fn classifies_multi_model_identities_and_fallback() {
        let r12 = classify_system_identity("Alienware", "Alienware Aurora R12", true);
        assert!(r12.is_verified);
        assert_eq!(r12.status_badge, "Verified");

        let r15 = classify_system_identity("Alienware", "Alienware Aurora R15", true);
        assert!(!r15.is_verified);
        assert_eq!(r15.status_badge, "Detected");

        let fb = classify_system_identity("", "", false);
        assert_eq!(fb.model, "Compatible Desktop");
        assert_eq!(fb.status_badge, "Fallback");
    }

    #[test]
    fn supports_profile_crud_and_alienfan_import() {
        let mut cfg = FanConfig::default();

        // Create custom profile
        let created = cfg.create_profile("Gaming Quiet").unwrap();
        assert_eq!(created, "Gaming Quiet");
        assert_eq!(cfg.active_profile, "Gaming Quiet");

        // Rename custom profile
        let renamed = cfg.rename_active_profile("Night Mode").unwrap();
        assert_eq!(renamed, "Night Mode");
        assert_eq!(cfg.active_profile, "Night Mode");

        // Delete custom profile reverts to Balanced
        let deleted = cfg.delete_active_profile().unwrap();
        assert_eq!(deleted, "Night Mode");
        assert_eq!(cfg.active_profile, "Balanced");

        // Built-ins cannot be renamed or deleted
        assert!(cfg.rename_active_profile("CustomBal").is_err());
        assert!(cfg.delete_active_profile().is_err());

        // Import simulated Alienfan binary profile
        let bytes = [0x00, 0x00, 0x1D, 0x00, 0x33, 0x14, 0x4C, 0x64, 0x64, 0x64];
        let pts = decode_alienfan_curve_bytes(&bytes);
        let imported = FanProfileData {
            name: "Alienfan".to_string(),
            builtin: false,
            kind: FanProfileKind::Curve,
            hysteresis_c: 3,
            response_delay_ms: 1500,
            fans: make_standard_fans(pts),
        };
        let active = cfg.upsert_imported_profile(imported);
        assert_eq!(active, "Alienfan");
        assert_eq!(cfg.active_profile, "Alienfan");
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 76)], None, Instant::now()),
            100
        );
    }

    #[test]
    fn decodes_exact_alienfan_binary_curves_and_boosts() {
        let b0 = [0x64u8, 0x0B, 0x10];
        let b1 = [0x64u8, 0x62, 0x11];
        assert_eq!(decode_alienfan_boost_bytes(&b0), Some((100, 4107)));
        assert_eq!(decode_alienfan_boost_bytes(&b1), Some((100, 4450)));

        let fan0_257 = [
            0x00, 0x00, 0x02, 0x2D, 0x1D, 0x00, 0x33, 0x14, 0x4C, 0x64, 0x64, 0x64,
        ];
        assert_eq!(
            decode_alienfan_curve_bytes(&fan0_257),
            vec![
                CurvePoint::new(0, 0),
                CurvePoint::new(2, 45),
                CurvePoint::new(29, 0),
                CurvePoint::new(51, 20),
                CurvePoint::new(76, 100),
                CurvePoint::new(100, 100),
            ]
        );
        assert_eq!(parse_alienfan_sensor_key("Fan-0-257"), Some((0, 257)));
    }

    #[test]
    fn evaluates_builtin_profiles_max_cool_and_manual_override() {
        let mut cfg = FanConfig::default();
        assert!(!cfg.active, "Fresh installs must default to BIOS Auto");
        cfg.active = true;

        cfg.select_profile("Max Cool").unwrap();
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 30)], None, Instant::now()),
            100
        );
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 1, &[(259, 30)], None, Instant::now()),
            100
        );

        cfg.select_profile("Balanced").unwrap();
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 38)], None, Instant::now()),
            12
        );
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 82)], None, Instant::now()),
            85
        );

        // Manual override on Fan 1 overrides Balanced curve cleanly
        cfg.active_profile_mut().unwrap().fans[1].manual_override = Some(68);
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 1, &[(259, 38)], None, Instant::now()),
            68
        );

        cfg.active = false;
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 90)], None, Instant::now()),
            0
        );
    }

    #[test]
    fn hysteresis_and_response_delay_prevent_hunting() {
        let t0 = Instant::now();
        let mut sm = FanSmoothingState::default();

        // First reading latches immediately at 60C
        assert_eq!(sm.update(60, 4, 1500, t0), 60);

        // Small dip of 2C (< 4C hysteresis) stays latched at 60C
        assert_eq!(sm.update(58, 4, 1500, t0 + Duration::from_secs(3)), 60);

        // Rise to 66C does not trigger before 1500ms response delay
        assert_eq!(sm.update(66, 4, 1500, t0 + Duration::from_secs(4)), 60);
        // Sustained 66C past 1500ms latches up to 66C
        assert_eq!(sm.update(66, 4, 1500, t0 + Duration::from_millis(5600)), 66);

        // Drop >= 4C (to 61C) needs 1500ms sustained drop before lowering
        assert_eq!(sm.update(61, 4, 1500, t0 + Duration::from_secs(6)), 66);
        assert_eq!(sm.update(61, 4, 1500, t0 + Duration::from_millis(7600)), 61);
    }

    #[test]
    fn relabels_sensor_262_and_links_nvidia_gpu_sensor() {
        assert_eq!(sensor_display_name(262), "Chassis / PCIe (262)");
        assert_eq!(
            format_nvidia_gpu_label("NVIDIA GeForce RTX 3080"),
            "RTX 3080 GPU (NVML)"
        );

        let mut cfg = FanConfig::default();
        cfg.active_profile_mut().unwrap().fans[1].curves[0].sensor_label =
            "GPU / Chassis (262)".to_string();
        cfg.active_profile_mut().unwrap().fans[1].curves[0].sensor_id = 262;
        cfg.ensure_builtins();
        assert_eq!(
            cfg.active_profile_ref().unwrap().fans[1].curves[0].sensor_label,
            "Chassis / PCIe (262)"
        );

        // Link Fan 1 to NVML GPU temp (e.g. 56C while CPU/chassis are cooler)
        cfg.active = true;
        {
            let fan1 = &mut cfg.active_profile_mut().unwrap().fans[1];
            fan1.linked_sensor_id = SENSOR_ID_NVIDIA_GPU;
            fan1.curves[0].sensor_id = SENSOR_ID_NVIDIA_GPU;
        }
        // Balanced curve at 55C=30%, 70C=58% -> at 56C = 32%
        let boost = evaluate_fan_target_boost_with_smoothing(
            &cfg,
            1,
            &[(257, 38), (259, 38), (262, 42), (SENSOR_ID_NVIDIA_GPU, 56)],
            None,
            Instant::now(),
        );
        assert_eq!(boost, 32);
    }

    #[test]
    fn custom_curve_toggle_off_zeros_target_and_restores_when_enabled() {
        let mut cfg = FanConfig::default();
        assert!(TEST_FAN_DURATION >= Duration::from_secs(6));
        cfg.active = false;
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 82)], None, Instant::now()),
            0
        );
        cfg.active = true;
        assert_eq!(
            evaluate_fan_target_boost_with_smoothing(&cfg, 0, &[(257, 82)], None, Instant::now()),
            85
        );
    }

    #[test]
    fn detects_wmi_interfaces_and_classifies_fan_capabilities() {
        assert_eq!(
            detect_wmi_interface_tag(
                r"ROOT\WMI:AWCCWmiMethodFunction.InstanceName='ACPI\PNP0C14\AMW1_0'",
                "AWCCWmiMethodFunction"
            ),
            "AMW1"
        );
        assert_eq!(
            detect_wmi_interface_tag("", "AWCCWmiMethodFunction"),
            "AMWW"
        );
        assert_eq!(detect_wmi_interface_tag("WMI2_Node", "WMI2"), "WMI2");
        assert_eq!(detect_wmi_interface_tag("AMW3_0", "AMW3"), "AMW3");

        let man = classify_fan_capabilities("AMWW", 2, &[0xA0, 0xA1, 0xA3], true);
        assert_eq!(man.control_mode, FanControlCapability::ManualZero);
        assert!(man.supports_manual_boost);

        let lvl2 = classify_fan_capabilities("AMW1", 2, &[1, 2], false);
        assert_eq!(lvl2.control_mode, FanControlCapability::LevelTwo);
        assert!(lvl2.supports_manual_boost);

        let auto_only = classify_fan_capabilities("WMI2", 2, &[1], false);
        assert_eq!(auto_only.control_mode, FanControlCapability::AutoOnly);
        assert!(!auto_only.supports_manual_boost);

        let mut tracker = SensorFailureTracker::new(MAX_CONSECUTIVE_WMI_FAILURES);
        assert!(!tracker.record_failure());
        assert!(!tracker.record_failure());
        assert!(tracker.record_failure());
        tracker.record_success();
        assert_eq!(tracker.consecutive_failures, 0);
    }
}
