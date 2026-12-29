use crate::fan::FanConfig;
#[cfg(windows)]
use crate::lighting::CREATE_NO_WINDOW;
use crate::lighting::{
    GradientSettings, GradientStyle, LightingConfig, LightingMode, MAX_ZONES, RgbColor,
    default_enabled_zones, default_zone_names,
};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::env;
use std::fs;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

const RUN_REG_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";
const RUN_REG_VALUE: &str = "AlienRGBRust";
const STARTUP_TASK_NAME: &str = "AlienRGBRust";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppTheme {
    #[default]
    EmberDark,
    #[serde(
        alias = "obsidian_dark",
        alias = "aurora_midnight",
        alias = "aurora_glass"
    )]
    ObsidianNeon,
    TransparentGlass,
    #[serde(alias = "stealth_carbon")]
    CleanLight,
    CrimsonCore,
}

impl AppTheme {
    pub const ALL: [Self; 5] = [
        Self::EmberDark,
        Self::ObsidianNeon,
        Self::TransparentGlass,
        Self::CleanLight,
        Self::CrimsonCore,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Self::EmberDark => "Ember Dark",
            Self::ObsidianNeon => "Obsidian Neon",
            Self::TransparentGlass => "Transparent Glass",
            Self::CleanLight => "Clean Light",
            Self::CrimsonCore => "Crimson Core",
        }
    }

    pub fn subtitle(self) -> &'static str {
        match self {
            Self::EmberDark => "Matte black & orange",
            Self::ObsidianNeon => "Dark slate & cyan",
            Self::TransparentGlass => "Frosted translucent",
            Self::CleanLight => "Bright & minimal",
            Self::CrimsonCore => "Charcoal & red",
        }
    }
}

fn default_hex_blue() -> String {
    "#00BFFF".to_string()
}

fn default_brightness() -> u8 {
    100
}

fn default_speed() -> u8 {
    50
}

fn default_phase() -> f32 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PresetEntry {
    // Legacy v1-v3 fields kept for seamless backward compatibility.
    #[serde(default = "default_hex_blue")]
    pub power: String,
    #[serde(default = "default_hex_blue")]
    pub ring: String,
    #[serde(default = "default_hex_blue")]
    pub zone2: String,
    #[serde(default = "default_hex_blue")]
    pub zone3: String,
    #[serde(default)]
    pub zone0_enabled: Option<bool>,
    #[serde(default)]
    pub zone1_enabled: Option<bool>,
    #[serde(default)]
    pub zone2_enabled: Option<bool>,
    #[serde(default)]
    pub zone3_enabled: Option<bool>,
    #[serde(default)]
    pub zone_names: Option<Vec<String>>,

    // v4+ fields.
    #[serde(default)]
    pub colors: Vec<String>,
    #[serde(default)]
    pub colors2: Vec<String>,
    #[serde(default)]
    pub enabled: Vec<bool>,
    #[serde(default)]
    pub names: Vec<String>,
    #[serde(default)]
    pub link_zones: bool,
    #[serde(default)]
    pub mode: LightingMode,
    #[serde(default = "default_brightness")]
    pub brightness: u8,
    #[serde(default = "default_speed")]
    pub speed: u8,

    // v5 Gradient fields.
    #[serde(default)]
    pub gradient_stops: Vec<String>,
    #[serde(default)]
    pub gradient_style: GradientStyle,
    #[serde(default)]
    pub gradient_reverse: bool,
    #[serde(default = "default_phase")]
    pub gradient_phase: f32,
}

impl PresetEntry {
    pub fn from_config(cfg: &LightingConfig) -> Self {
        Self {
            power: cfg.colors[0].to_hex(),
            ring: cfg.colors[1].to_hex(),
            zone2: cfg.colors[2].to_hex(),
            zone3: cfg.colors[3].to_hex(),
            zone0_enabled: None,
            zone1_enabled: None,
            zone2_enabled: None,
            zone3_enabled: None,
            zone_names: None,
            colors: cfg.colors.iter().map(|c| c.to_hex()).collect(),
            colors2: cfg.colors2.iter().map(|c| c.to_hex()).collect(),
            enabled: cfg.enabled.to_vec(),
            names: cfg.names.to_vec(),
            link_zones: cfg.link_zones,
            mode: cfg.mode,
            brightness: cfg.brightness,
            speed: cfg.speed,
            gradient_stops: cfg
                .gradient
                .normalized_stops()
                .into_iter()
                .map(|c| c.to_hex())
                .collect(),
            gradient_style: cfg.gradient.style,
            gradient_reverse: cfg.gradient.reverse,
            gradient_phase: cfg.gradient.phase_offset,
        }
    }

    pub fn to_config(&self) -> Result<LightingConfig, String> {
        let mut colors = [RgbColor::ALIENWARE_BLUE; MAX_ZONES];
        let mut colors2 = [RgbColor::CYBER_PINK; MAX_ZONES];
        let mut enabled = default_enabled_zones();
        let mut names = default_zone_names();

        colors[0] = RgbColor::from_hex(&self.power)?;
        colors[1] = RgbColor::from_hex(&self.ring)?;
        colors[2] = RgbColor::from_hex(&self.zone2)?;
        colors[3] = RgbColor::from_hex(&self.zone3)?;

        if self.enabled.is_empty() {
            if let Some(e) = self.zone0_enabled {
                enabled[0] = e;
            }
            if let Some(e) = self.zone1_enabled {
                enabled[1] = e;
            }
            if let Some(e) = self.zone2_enabled {
                enabled[2] = e;
            }
            if let Some(e) = self.zone3_enabled {
                enabled[3] = e;
            }
        }
        if self.names.is_empty()
            && let Some(legacy_names) = &self.zone_names
        {
            for (i, n) in legacy_names.iter().take(MAX_ZONES).enumerate() {
                if !n.trim().is_empty() {
                    names[i] = migrate_zone_name(i, n);
                }
            }
        }

        for i in 0..MAX_ZONES {
            if let Some(hex) = self.colors.get(i) {
                colors[i] = RgbColor::from_hex(hex)?;
            }
            if let Some(hex2) = self.colors2.get(i) {
                colors2[i] = RgbColor::from_hex(hex2)?;
            }
            if let Some(&en) = self.enabled.get(i) {
                enabled[i] = en;
            }
            if let Some(name) = self.names.get(i)
                && !name.trim().is_empty()
            {
                names[i] = migrate_zone_name(i, name);
            }
        }

        let gradient = if self.gradient_stops.is_empty() {
            GradientSettings::default()
        } else {
            let mut stops = Vec::new();
            for hex in self.gradient_stops.iter().take(4) {
                stops.push(RgbColor::from_hex(hex)?);
            }
            if stops.len() == 1 {
                stops.push(colors[1]);
            }
            GradientSettings {
                stops,
                style: self.gradient_style,
                reverse: self.gradient_reverse,
                phase_offset: self.gradient_phase.clamp(0.0, 1.0),
            }
        };

        Ok(LightingConfig {
            mode: self.mode,
            colors,
            colors2,
            enabled,
            names,
            link_zones: self.link_zones,
            hardware_only_sync: false,
            brightness: self.brightness.min(100),
            speed: self.speed.clamp(10, 100),
            gradient,
        })
    }

    /// Clamps numeric settings and truncates vectors/strings to safe bounds.
    pub fn sanitize(&mut self) {
        self.power = self.power.trim().chars().take(16).collect();
        self.ring = self.ring.trim().chars().take(16).collect();
        self.zone2 = self.zone2.trim().chars().take(16).collect();
        self.zone3 = self.zone3.trim().chars().take(16).collect();
        if let Some(ref mut zn) = self.zone_names {
            zn.truncate(MAX_ZONES);
            for s in zn {
                *s = s.trim().chars().take(48).collect();
            }
        }
        self.colors.truncate(MAX_ZONES);
        self.colors2.truncate(MAX_ZONES);
        self.enabled.truncate(MAX_ZONES);
        self.names.truncate(MAX_ZONES);
        for s in &mut self.names {
            *s = s.trim().chars().take(48).collect();
        }
        self.brightness = self.brightness.min(100);
        self.speed = self.speed.clamp(10, 100);
        self.gradient_stops.truncate(4);
        self.gradient_phase = if self.gradient_phase.is_finite() {
            self.gradient_phase.clamp(0.0, 1.0)
        } else {
            0.5
        };
    }

    pub fn preview_stops(&self) -> Vec<RgbColor> {
        if !self.gradient_stops.is_empty() {
            let parsed: Vec<RgbColor> = self
                .gradient_stops
                .iter()
                .filter_map(|h| RgbColor::from_hex(h).ok())
                .collect();
            if parsed.len() >= 2 {
                return parsed;
            }
        }
        let p = RgbColor::from_hex(&self.power).unwrap_or(RgbColor::ALIENWARE_BLUE);
        let r = RgbColor::from_hex(&self.ring).unwrap_or(RgbColor::CYBER_MINT);
        vec![p, r]
    }
}

fn migrate_zone_name(idx: usize, name: &str) -> String {
    match (idx, name) {
        (1, "Front Tron Ring") => "Front Small Ring".to_string(),
        (2, "Side Logo / Accent" | "Inside Chassis") => "Front Mesh Ring".to_string(),
        (3, "Chassis / Extra" | "Extra Zone 3" | "Chassis Sides") => {
            "Side ALIENWARE Logo".to_string()
        }
        _ => name.to_string(),
    }
}

fn default_ui_scale() -> f32 {
    1.0
}

pub const BUILTIN_SCENE_NAMES: [&str; 8] = [
    "Cyberpunk",
    "Northern Lights",
    "Solar Flare",
    "Cotton Candy",
    "Vaporwave",
    "Matrix Pulse",
    "Ice Storm",
    "Stealth",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PresetsFile {
    #[serde(default)]
    pub app_theme: AppTheme,
    #[serde(default)]
    pub start_with_windows: bool,
    #[serde(default)]
    pub minimize_to_tray: bool,
    #[serde(default)]
    pub launch_minimized: bool,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default)]
    pub hide_unused_zones: bool,
    #[serde(default)]
    pub zones_confirmed: bool,
    #[serde(default)]
    pub hardware_only_sync: bool,
    #[serde(default)]
    pub state: Option<PresetEntry>,
    #[serde(default)]
    pub fan: FanConfig,
    #[serde(default)]
    pub presets: BTreeMap<String, PresetEntry>,
}

impl Default for PresetsFile {
    fn default() -> Self {
        Self {
            app_theme: AppTheme::default(),
            start_with_windows: false,
            minimize_to_tray: false,
            launch_minimized: false,
            ui_scale: 1.0,
            hide_unused_zones: false,
            zones_confirmed: false,
            hardware_only_sync: false,
            state: None,
            fan: FanConfig::default(),
            presets: BTreeMap::new(),
        }
    }
}

fn make_scene(stops: &[&str], style: GradientStyle, speed: u8, mode: LightingMode) -> PresetEntry {
    let parsed: Vec<RgbColor> = stops
        .iter()
        .filter_map(|h| RgbColor::from_hex(h).ok())
        .collect();
    let first = parsed.first().copied().unwrap_or(RgbColor::ALIENWARE_BLUE);
    let second = parsed.get(1).copied().unwrap_or(first);
    let last = parsed.last().copied().unwrap_or(second);

    PresetEntry::from_config(&LightingConfig {
        mode,
        colors: [first, second, last, first, first, second, last, first],
        speed,
        gradient: GradientSettings {
            stops: parsed,
            style,
            reverse: false,
            phase_offset: 0.5,
        },
        ..Default::default()
    })
}

impl PresetsFile {
    pub fn starter() -> Self {
        let mut presets = BTreeMap::new();
        presets.insert(
            "Cyberpunk".to_string(),
            make_scene(
                &["#00F5FF", "#FF00AA", "#6A00FF"],
                GradientStyle::Flowing,
                55,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Northern Lights".to_string(),
            make_scene(
                &["#00FF88", "#00E5FF", "#0066FF"],
                GradientStyle::Flowing,
                40,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Solar Flare".to_string(),
            make_scene(
                &["#FFD700", "#FF8800", "#DC143C"],
                GradientStyle::Flowing,
                50,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Cotton Candy".to_string(),
            make_scene(
                &["#FF99CC", "#7EC8FF", "#B388FF"],
                GradientStyle::Spatial,
                45,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Vaporwave".to_string(),
            make_scene(
                &["#FF2A85", "#FF7B00", "#00D4C8"],
                GradientStyle::Flowing,
                50,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Matrix Pulse".to_string(),
            make_scene(
                &["#66FF00", "#008833", "#000000"],
                GradientStyle::Flowing,
                45,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Ice Storm".to_string(),
            make_scene(
                &["#FFFFFF", "#99E6FF", "#0047AB"],
                GradientStyle::Spatial,
                40,
                LightingMode::Gradient,
            ),
        );
        presets.insert(
            "Stealth".to_string(),
            make_scene(
                &["#000000", "#000000"],
                GradientStyle::Spatial,
                50,
                LightingMode::Off,
            ),
        );

        Self {
            app_theme: AppTheme::EmberDark,
            start_with_windows: false,
            minimize_to_tray: false,
            launch_minimized: false,
            ui_scale: 1.0,
            hide_unused_zones: false,
            zones_confirmed: false,
            hardware_only_sync: false,
            state: presets.get("Cyberpunk").cloned(),
            fan: FanConfig::default(),
            presets,
        }
    }

    pub fn load_or_create(path: &Path) -> Result<Self, String> {
        if !path.exists() {
            let starter = Self::starter();
            let _ = starter.save(path);
            return Ok(starter);
        }
        let text = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let mut parsed: Self = toml::from_str(&text)
            .map_err(|e| format!("Failed to parse {}: {e}", path.display()))?;
        for (name, entry) in Self::starter().presets {
            parsed.presets.entry(name).or_insert(entry);
        }
        parsed.fan.ensure_builtins();
        // Auto-lock confirmed zone visibility when migrating an existing config whose
        // owner already disabled unused channels (e.g., 2-zone R12).
        if !text.contains("hide_unused_zones")
            && let Some(ref st) = parsed.state
            && st.enabled.iter().take(4).any(|&e| !e)
        {
            parsed.hide_unused_zones = true;
            parsed.zones_confirmed = true;
        }
        parsed.sanitize();
        Ok(parsed)
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let text = toml::to_string_pretty(self)
            .map_err(|e| format!("Failed to serialize presets: {e}"))?;
        fs::write(path, text).map_err(|e| format!("Failed to write {}: {e}", path.display()))
    }

    pub fn export_profile(&self, path: &Path) -> Result<(), String> {
        self.save(path)
    }

    pub fn import_profile(path: &Path) -> Result<Self, String> {
        let text = fs::read_to_string(path)
            .map_err(|e| format!("Failed to read {}: {e}", path.display()))?;
        let mut parsed: Self = toml::from_str(&text)
            .map_err(|e| format!("Invalid profile {}: {e}", path.display()))?;
        parsed.fan.ensure_builtins();
        parsed.sanitize();
        Ok(parsed)
    }

    /// Sanitizes all lighting and fan bounds, truncates oversized arrays/strings,
    /// and guarantees sorted/deduplicated fan curve points.
    pub fn sanitize(&mut self) {
        self.ui_scale = if self.ui_scale.is_finite() {
            self.ui_scale.clamp(0.85, 1.30)
        } else {
            1.0
        };
        if let Some(ref mut st) = self.state {
            st.sanitize();
        }
        self.fan.sanitize();
        let entries = std::mem::take(&mut self.presets);
        for (k, mut v) in entries.into_iter().take(64) {
            let key: String = k.trim().chars().take(48).collect();
            if !key.is_empty() {
                v.sanitize();
                self.presets.insert(key, v);
            }
        }
    }

    pub fn current_config(&self) -> LightingConfig {
        let mut cfg = self
            .state
            .as_ref()
            .and_then(|s| s.to_config().ok())
            .or_else(|| {
                self.presets
                    .get("Cyberpunk")
                    .and_then(|s| s.to_config().ok())
            })
            .unwrap_or_default();
        cfg.hardware_only_sync = self.hardware_only_sync;
        cfg
    }

    pub fn set_state(&mut self, cfg: &LightingConfig) {
        self.hardware_only_sync = cfg.hardware_only_sync;
        self.state = Some(PresetEntry::from_config(cfg));
    }

    pub fn upsert_preset(&mut self, name: &str, cfg: &LightingConfig) {
        self.presets
            .insert(name.to_string(), PresetEntry::from_config(cfg));
    }

    pub fn is_builtin_preset(name: &str) -> bool {
        BUILTIN_SCENE_NAMES
            .iter()
            .any(|b| b.eq_ignore_ascii_case(name))
    }

    pub fn delete_preset(&mut self, name: &str) -> Result<(), String> {
        if Self::is_builtin_preset(name) {
            return Err("Built-in scenes cannot be deleted.".to_string());
        }
        let key = self
            .presets
            .keys()
            .find(|k| k.eq_ignore_ascii_case(name))
            .cloned()
            .ok_or_else(|| format!("Scene '{name}' not found."))?;
        self.presets.remove(&key);
        Ok(())
    }

    pub fn get_preset_preserving_hardware(&self, name: &str) -> Result<LightingConfig, String> {
        let mut cfg = self.get_preset(name)?;
        let cur = self.current_config();
        cfg.enabled = cur.enabled;
        cfg.names = cur.names;
        cfg.hardware_only_sync = self.hardware_only_sync;
        Ok(cfg)
    }

    pub fn get_preset(&self, name: &str) -> Result<LightingConfig, String> {
        let entry = self
            .presets
            .get(name)
            .or_else(|| {
                self.presets
                    .iter()
                    .find(|(k, _)| k.eq_ignore_ascii_case(name))
                    .map(|(_, v)| v)
            })
            .ok_or_else(|| {
                let available: Vec<&str> = self.presets.keys().map(String::as_str).collect();
                format!(
                    "Preset '{name}' not found in presets.toml (available: {})",
                    if available.is_empty() {
                        "<none>".to_string()
                    } else {
                        available.join(", ")
                    }
                )
            })?;
        entry.to_config()
    }
}

pub fn default_presets_path() -> PathBuf {
    env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("presets.toml")))
        .unwrap_or_else(|| PathBuf::from("presets.toml"))
}

pub fn format_startup_command(exe_path: &Path) -> String {
    format!("\"{}\" --minimized", exe_path.display())
}

#[cfg(windows)]
fn run_reg(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("reg");
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    cmd.output()
}

#[cfg(windows)]
fn run_schtasks(args: &[&str]) -> std::io::Result<std::process::Output> {
    let mut cmd = Command::new("schtasks");
    cmd.args(args).creation_flags(CREATE_NO_WINDOW);
    cmd.output()
}

#[cfg(windows)]
pub fn is_startup_enabled() -> bool {
    if let Ok(out) = run_schtasks(&["/Query", "/TN", STARTUP_TASK_NAME])
        && out.status.success()
    {
        return true;
    }
    let Ok(out) = run_reg(&["query", RUN_REG_KEY, "/v", RUN_REG_VALUE]) else {
        return false;
    };
    out.status.success()
}

#[cfg(not(windows))]
pub fn is_startup_enabled() -> bool {
    false
}

#[cfg(windows)]
pub fn set_startup_enabled(enable: bool) -> Result<(), String> {
    if enable {
        let exe =
            env::current_exe().map_err(|e| format!("Could not resolve executable path: {e}"))?;
        let task_tr = format_startup_command(&exe);
        let out = run_schtasks(&[
            "/Create",
            "/TN",
            STARTUP_TASK_NAME,
            "/TR",
            &task_tr,
            "/SC",
            "ONLOGON",
            "/RL",
            "HIGHEST",
            "/F",
        ])
        .map_err(|e| format!("Failed to register startup task: {e}"))?;
        if !out.status.success() {
            return Err(format!(
                "Startup task creation failed (run as Administrator): {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        let _ = run_reg(&["delete", RUN_REG_KEY, "/v", RUN_REG_VALUE, "/f"]);
        let _ = run_schtasks(&["/Delete", "/TN", "AuroraRGB", "/F"]);
    } else {
        let _ = run_schtasks(&["/Delete", "/TN", "AuroraRGB", "/F"]);
        let out = run_schtasks(&["/Delete", "/TN", STARTUP_TASK_NAME, "/F"]);
        if let Ok(o) = out
            && !o.status.success()
        {
            let stderr = String::from_utf8_lossy(&o.stderr).to_ascii_lowercase();
            if !stderr.contains("cannot find") && !stderr.contains("does not exist") {
                return Err(format!(
                    "Startup task deletion failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
        }
        let reg_out = run_reg(&["delete", RUN_REG_KEY, "/v", RUN_REG_VALUE, "/f"]);
        if let Ok(o) = reg_out
            && !o.status.success()
        {
            let stderr = String::from_utf8_lossy(&o.stderr).to_ascii_lowercase();
            if !stderr.contains("unable to find") {
                return Err(format!(
                    "Registry delete failed: {}",
                    String::from_utf8_lossy(&o.stderr).trim()
                ));
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
pub fn set_startup_enabled(_enable: bool) -> Result<(), String> {
    Err("Windows startup registration is only supported on Windows.".to_string())
}

/// Native Windows Open/Save `.toml` file dialog via `comdlg32.dll` (zero CMD flash, zero crates).
#[cfg(windows)]
pub fn pick_profile_file(save: bool, default_name: &str) -> Option<PathBuf> {
    #[repr(C)]
    struct OpenFileNameW {
        l_struct_size: u32,
        hwnd_owner: isize,
        h_instance: isize,
        lpstr_filter: *const u16,
        lpstr_custom_filter: *mut u16,
        n_max_custom_filter: u32,
        n_filter_index: u32,
        lpstr_file: *mut u16,
        n_max_file: u32,
        lpstr_file_title: *mut u16,
        n_max_file_title: u32,
        lpstr_initial_dir: *const u16,
        lpstr_title: *const u16,
        flags: u32,
        n_file_offset: u16,
        n_file_extension: u16,
        lpstr_def_ext: *const u16,
        l_cust_data: isize,
        lpfn_hook: isize,
        lp_template_name: *const u16,
        pv_reserved: *mut core::ffi::c_void,
        dw_reserved: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(lpofn: *mut OpenFileNameW) -> i32;
        fn GetSaveFileNameW(lpofn: *mut OpenFileNameW) -> i32;
    }

    let filter: Vec<u16> = "TOML Profiles (*.toml)\0*.toml\0All Files (*.*)\0*.*\0\0"
        .encode_utf16()
        .collect();
    let title: Vec<u16> = if save {
        "Export Aurora RGB Profile\0"
    } else {
        "Import Aurora RGB Profile\0"
    }
    .encode_utf16()
    .collect();
    let def_ext: Vec<u16> = "toml\0".encode_utf16().collect();

    let mut file_buf = vec![0u16; 512];
    for (i, ch) in default_name.encode_utf16().take(500).enumerate() {
        file_buf[i] = ch;
    }

    const OFN_OVERWRITEPROMPT: u32 = 0x0000_0002;
    const OFN_PATHMUSTEXIST: u32 = 0x0000_0800;
    const OFN_FILEMUSTEXIST: u32 = 0x0000_1000;
    const OFN_NOCHANGEDIR: u32 = 0x0000_0008;

    let mut ofn = OpenFileNameW {
        l_struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
        hwnd_owner: 0,
        h_instance: 0,
        lpstr_filter: filter.as_ptr(),
        lpstr_custom_filter: std::ptr::null_mut(),
        n_max_custom_filter: 0,
        n_filter_index: 1,
        lpstr_file: file_buf.as_mut_ptr(),
        n_max_file: file_buf.len() as u32,
        lpstr_file_title: std::ptr::null_mut(),
        n_max_file_title: 0,
        lpstr_initial_dir: std::ptr::null(),
        lpstr_title: title.as_ptr(),
        flags: OFN_NOCHANGEDIR
            | OFN_PATHMUSTEXIST
            | if save {
                OFN_OVERWRITEPROMPT
            } else {
                OFN_FILEMUSTEXIST
            },
        n_file_offset: 0,
        n_file_extension: 0,
        lpstr_def_ext: def_ext.as_ptr(),
        l_cust_data: 0,
        lpfn_hook: 0,
        lp_template_name: std::ptr::null(),
        pv_reserved: std::ptr::null_mut(),
        dw_reserved: 0,
        flags_ex: 0,
    };

    let ok = unsafe {
        if save {
            GetSaveFileNameW(&mut ofn)
        } else {
            GetOpenFileNameW(&mut ofn)
        }
    };
    if ok == 0 {
        return None;
    }
    let len = file_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(file_buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&file_buf[..len])))
}

#[cfg(not(windows))]
pub fn pick_profile_file(_save: bool, _default_name: &str) -> Option<PathBuf> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrips_v5_gradient_themes_and_curated_scenes() {
        let mut pf = PresetsFile::starter();
        pf.app_theme = AppTheme::TransparentGlass;
        for scene in [
            "Cyberpunk",
            "Northern Lights",
            "Solar Flare",
            "Cotton Candy",
            "Vaporwave",
            "Matrix Pulse",
            "Ice Storm",
            "Stealth",
        ] {
            assert!(pf.get_preset(scene).is_ok(), "missing scene {scene}");
        }

        let custom = LightingConfig {
            mode: LightingMode::Gradient,
            gradient: GradientSettings {
                stops: vec![
                    RgbColor::from_hex("#00F5FF").unwrap(),
                    RgbColor::from_hex("#FF00AA").unwrap(),
                    RgbColor::from_hex("#6A00FF").unwrap(),
                    RgbColor::from_hex("#FFFFFF").unwrap(),
                ],
                style: GradientStyle::Spatial,
                reverse: true,
                phase_offset: 0.75,
            },
            ..Default::default()
        };
        pf.upsert_preset("StudioGrad", &custom);

        let text = toml::to_string_pretty(&pf).unwrap();
        let parsed: PresetsFile = toml::from_str(&text).unwrap();
        assert_eq!(parsed.app_theme, AppTheme::TransparentGlass);
        let loaded = parsed.get_preset("studiograd").unwrap();
        assert_eq!(loaded, custom);
    }

    #[test]
    fn parses_legacy_v1_preset_entry() {
        let legacy = r##"
[presets.old]
power = "#FF0055"
ring = "#00FF88"
"##;
        let parsed: PresetsFile = toml::from_str(legacy).unwrap();
        let cfg = parsed.get_preset("old").unwrap();
        assert_eq!(cfg.mode, LightingMode::Static);
        assert_eq!(cfg.brightness, 100);
        assert_eq!(cfg.enabled, default_enabled_zones());
        assert_eq!(cfg.names[1], "Front Small Ring");
        assert_eq!(cfg.names[2], "Front Mesh Ring");
        assert_eq!(cfg.names[3], "Side ALIENWARE Logo");
    }

    #[test]
    fn formats_startup_command_quoted() {
        let cmd = format_startup_command(Path::new(r"C:\Apps\r12 rgb\r12-rgb.exe"));
        assert_eq!(cmd, r#""C:\Apps\r12 rgb\r12-rgb.exe" --minimized"#);
    }

    #[test]
    fn roundtrips_fan_config_in_presets_toml() {
        let mut pf = PresetsFile::starter();
        pf.fan.select_profile("Performance").unwrap();
        let text = toml::to_string_pretty(&pf).unwrap();
        let mut parsed: PresetsFile = toml::from_str(&text).unwrap();
        parsed.fan.ensure_builtins();
        assert_eq!(parsed.fan.active_profile, "Performance");
        assert!(parsed.fan.profiles.len() >= 4);
        assert_eq!(parsed.fan.profiles[0].fans[0].curves[0].sensor_id, 257);
    }

    #[test]
    fn migrates_legacy_theme_aliases_to_v7_themes() {
        let toml_text = r#"app_theme = "obsidian_dark""#;
        let parsed: PresetsFile = toml::from_str(toml_text).unwrap();
        assert_eq!(parsed.app_theme, AppTheme::ObsidianNeon);
        assert_eq!(PresetsFile::starter().app_theme, AppTheme::EmberDark);
    }

    #[test]
    fn preserves_hardware_mask_and_deletes_only_custom_scenes() {
        let mut pf = PresetsFile::starter();
        let mut cfg = pf.current_config();
        cfg.enabled = [true, true, false, false, false, false, false, false];
        cfg.names[0] = "Top Alien".to_string();
        pf.set_state(&cfg);
        pf.upsert_preset("My Custom Glow", &cfg);

        // Applying a built-in scene preserves active zone mask and custom names
        let cyber = pf.get_preset_preserving_hardware("Cyberpunk").unwrap();
        assert_eq!(cyber.enabled, cfg.enabled);
        assert_eq!(cyber.names[0], "Top Alien");

        // Built-in scenes cannot be deleted, custom scenes can
        assert!(pf.delete_preset("Cyberpunk").is_err());
        assert!(pf.delete_preset("my custom glow").is_ok());
        assert!(pf.get_preset("My Custom Glow").is_err());
    }

    #[test]
    fn sanitize_clamps_out_of_range_and_dedups_curves() {
        use crate::fan::CurvePoint;

        let mut pf = PresetsFile::starter();
        pf.ui_scale = 4.5;
        if let Some(ref mut st) = pf.state {
            st.brightness = 250;
            st.speed = 2;
            st.gradient_phase = f32::NAN;
            st.enabled = vec![true; 20];
            st.names = vec!["A".repeat(120); 12];
            st.gradient_stops = vec!["#FF0000".to_string(); 8];
        }
        {
            let bal = &mut pf.fan.profiles[1];
            bal.hysteresis_c = 42;
            bal.response_delay_ms = 99_999;
            bal.fans[0].max_boost = 220;
            bal.fans[0].manual_override = Some(150);
            bal.fans[0].curves[0].points = vec![
                CurvePoint {
                    temp_c: 150,
                    boost_pct: 120,
                },
                CurvePoint {
                    temp_c: 40,
                    boost_pct: 30,
                },
                CurvePoint {
                    temp_c: 40,
                    boost_pct: 55,
                },
                CurvePoint {
                    temp_c: 0,
                    boost_pct: 10,
                },
            ];
        }

        pf.sanitize();

        assert_eq!(pf.ui_scale, 1.30);
        let st = pf.state.as_ref().unwrap();
        assert_eq!(st.brightness, 100);
        assert_eq!(st.speed, 10);
        assert_eq!(st.gradient_phase, 0.5);
        assert_eq!(st.enabled.len(), MAX_ZONES);
        assert_eq!(st.names.len(), MAX_ZONES);
        assert_eq!(st.names[0].len(), 48);
        assert_eq!(st.gradient_stops.len(), 4);

        let bal = &pf.fan.profiles[1];
        assert_eq!(bal.hysteresis_c, 15);
        assert_eq!(bal.response_delay_ms, 10_000);
        assert_eq!(bal.fans[0].max_boost, 100);
        assert_eq!(bal.fans[0].manual_override, Some(100));
        assert_eq!(
            bal.fans[0].curves[0].points,
            vec![
                CurvePoint {
                    temp_c: 0,
                    boost_pct: 10
                },
                CurvePoint {
                    temp_c: 40,
                    boost_pct: 30
                },
                CurvePoint {
                    temp_c: 100,
                    boost_pct: 100
                },
            ]
        );
    }
}
