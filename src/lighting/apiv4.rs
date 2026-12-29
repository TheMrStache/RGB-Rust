use super::{
    ApiVersion, ElcConfig, GradientStyle, HW_MODE_COLOR, HardwareAction, HidTransport,
    LightingBackend, LightingCapabilities, LightingConfig, LightingMode, MAX_ZONES, PID_AW_ELC,
    RealHidTransport, RgbColor, STATIC_DURATION_MS, STATIC_TEMPO, VID_ALIENWARE,
    VerificationStatus, ZONE_POWER, ZONE_RING, is_confirmed_aw_elc,
};
use hidapi::{DeviceInfo, HidApi, HidDevice};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

/// AW-ELC APIv4 reports are 33 bytes starting with 0x03; hidapi on Windows prepends Report ID 0x00.
pub const AW_ELC_REPORT_LEN: usize = 33;
pub const HIDAPI_REPORT_LEN: usize = AW_ELC_REPORT_LEN + 1;

const REPORT_PREFIX_ELC: u8 = 0x03;
const CMD_REQUEST: u8 = 0x20;
const CMD_USER_ANIM: u8 = 0x21;
const CMD_POWER_ANIM: u8 = 0x22;
const CMD_SELECT_ZONES: u8 = 0x23;
const CMD_ADD_ACTION: u8 = 0x24;
const CMD_DIM: u8 = 0x26;
const CMD_SET_ONE_COLOR: u8 = 0x27;

const REQ_FIRMWARE_VERSION: u8 = 0x00;
const REQ_ELC_CONFIG: u8 = 0x02;

const ANIM_NEW: u16 = 0x0001;
const ANIM_FINISH_SAVE: u16 = 0x0002;
const ANIM_FINISH_PLAY: u16 = 0x0003;
const ANIM_REMOVE: u16 = 0x0004;
const ANIM_SET_DEFAULT: u16 = 0x0006;

const VOLATILE_SLOT: u16 = 0xFFFF;
const POWER_AC_ON_SLOT: u16 = 0x005C;
const NVM_DEFAULT_SLOT: u16 = 0x0061;

const HW_PACKET_DELAY: Duration = Duration::from_millis(50);
const DIRECT_STATIC_DELAY: Duration = Duration::from_millis(50);
const HW_FINISH_DELAY: Duration = Duration::from_millis(150);
const STREAM_PACKET_DELAY_2ZONE: Duration = Duration::from_millis(25);
const STREAM_PACKET_DELAY_4ZONE: Duration = Duration::from_millis(25);
/// Minimum fixed cadence for smooth dirty-zone `0x27` animation streaming on FW v1.1.12
/// (~10 FPS across 4 zones at 25 ms/packet, capped at 15 FPS on 2 zones; no double-sleeping).
pub const STREAM_FRAME_CADENCE: Duration = Duration::from_millis(67);
const NVM_SAVE_DELAY: Duration = Duration::from_millis(120);
const NVM_FINISH_DELAY: Duration = Duration::from_millis(250);

pub const PLATFORM_AURORA_R12: u16 = 0x080C;
pub const PLATFORM_AURORA_R14_A: u16 = 0x0A58;
pub const PLATFORM_AURORA_R14_B: u16 = 0x0A59;
pub const PLATFORM_AURORA_R14_C: u16 = 0x0B2B;

pub fn is_r14_platform(platform_id: Option<u16>) -> bool {
    matches!(
        platform_id,
        Some(PLATFORM_AURORA_R14_A | PLATFORM_AURORA_R14_B | PLATFORM_AURORA_R14_C)
    )
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AwElcCommand {
    /// 0x20 Read-only controller query (firmware version, status, ELC config, animation count).
    Request { subcommand: u8 },
    /// 0x21 User/NVM animation state command.
    UserAnim { subcommand: u16, slot: u16 },
    /// 0x22 Hardware power-state slot command (slots 0x005B..0x0060; 0x005C = AC Power ON).
    PowerAnim { subcommand: u16, slot: u16 },
    /// 0x23 Select a single zone ID for subsequent 0x24 actions.
    SelectZone { zone: u8 },
    /// 0x23 Select multiple zone IDs for subsequent 0x24 actions.
    SelectZones { loop_anim: bool, zones: Vec<u8> },
    /// 0x24 Up to 3 hardware actions (8 bytes each).
    AddActions { actions: Vec<HardwareAction> },
    /// 0x26 Hardware dimming (0 = 100% bright, 100 = Off) across zone IDs.
    Dim { dim_percent: u8, zones: Vec<u8> },
    /// 0x27 Direct volatile static color across one or more zone IDs (AW-ELC APIv4).
    SetOneColor { color: RgbColor, zones: Vec<u8> },
}

impl AwElcCommand {
    pub fn reset_volatile() -> Self {
        Self::UserAnim {
            subcommand: ANIM_REMOVE,
            slot: VOLATILE_SLOT,
        }
    }

    pub fn start_volatile() -> Self {
        Self::UserAnim {
            subcommand: ANIM_NEW,
            slot: VOLATILE_SLOT,
        }
    }

    pub fn execute_volatile() -> Self {
        Self::UserAnim {
            subcommand: ANIM_FINISH_PLAY,
            slot: VOLATILE_SLOT,
        }
    }

    pub fn to_hid_report(&self) -> [u8; HIDAPI_REPORT_LEN] {
        let mut buf = [0u8; HIDAPI_REPORT_LEN];
        buf[1] = REPORT_PREFIX_ELC;

        match self {
            Self::Request { subcommand } => {
                buf[2] = CMD_REQUEST;
                buf[3] = *subcommand;
            }
            Self::UserAnim { subcommand, slot } => {
                buf[2] = CMD_USER_ANIM;
                buf[3] = (subcommand >> 8) as u8;
                buf[4] = (subcommand & 0xFF) as u8;
                buf[5] = (slot >> 8) as u8;
                buf[6] = (slot & 0xFF) as u8;
            }
            Self::PowerAnim { subcommand, slot } => {
                buf[2] = CMD_POWER_ANIM;
                buf[3] = (subcommand >> 8) as u8;
                buf[4] = (subcommand & 0xFF) as u8;
                buf[5] = (slot >> 8) as u8;
                buf[6] = (slot & 0xFF) as u8;
            }
            Self::SelectZone { zone } => {
                buf[2] = CMD_SELECT_ZONES;
                buf[3] = 0x01;
                buf[4] = 0x00;
                buf[5] = 0x01;
                buf[6] = *zone;
            }
            Self::SelectZones { loop_anim, zones } => {
                let count = zones.len().min(25);
                buf[2] = CMD_SELECT_ZONES;
                buf[3] = u8::from(*loop_anim);
                buf[4] = 0x00;
                buf[5] = count as u8;
                for (i, &z) in zones.iter().take(count).enumerate() {
                    buf[6 + i] = z;
                }
            }
            Self::AddActions { actions } => {
                buf[2] = CMD_ADD_ACTION;
                for (i, act) in actions.iter().take(3).enumerate() {
                    let base = 3 + 8 * i;
                    buf[base] = act.mode;
                    buf[base + 1] = (act.duration_ms >> 8) as u8;
                    buf[base + 2] = (act.duration_ms & 0xFF) as u8;
                    buf[base + 3] = (act.tempo >> 8) as u8;
                    buf[base + 4] = (act.tempo & 0xFF) as u8;
                    buf[base + 5] = act.color.r;
                    buf[base + 6] = act.color.g;
                    buf[base + 7] = act.color.b;
                }
            }
            Self::Dim { dim_percent, zones } => {
                let count = zones.len().min(25);
                buf[2] = CMD_DIM;
                buf[3] = (*dim_percent).min(100);
                buf[4] = 0x00;
                buf[5] = count as u8;
                for (i, &z) in zones.iter().take(count).enumerate() {
                    buf[6 + i] = z;
                }
            }
            Self::SetOneColor { color, zones } => {
                let count = zones.len().min(26);
                buf[2] = CMD_SET_ONE_COLOR;
                buf[3] = color.r;
                buf[4] = color.g;
                buf[5] = color.b;
                buf[6] = 0x00;
                buf[7] = count as u8;
                for (i, &z) in zones.iter().take(count).enumerate() {
                    buf[8 + i] = z;
                }
            }
        }

        buf
    }
}

fn matches_aw_elc_info(info: &DeviceInfo) -> bool {
    is_confirmed_aw_elc(
        info.vendor_id(),
        info.product_id(),
        info.usage_page(),
        info.usage(),
    )
}

/// Validates and aligns an Aurora R14 input reply where leading Report ID or stale bytes shifted.
pub fn cleanup_r14_input_reply(raw: &[u8], expected_subcmd: u8) -> Option<[u8; HIDAPI_REPORT_LEN]> {
    if raw.len() >= 7
        && raw[1] == REPORT_PREFIX_ELC
        && raw[2] == CMD_REQUEST
        && raw[3] == expected_subcmd
    {
        let mut out = [0u8; HIDAPI_REPORT_LEN];
        let n = raw.len().min(HIDAPI_REPORT_LEN);
        out[..n].copy_from_slice(&raw[..n]);
        return Some(out);
    }
    if raw.len() >= 6
        && raw[0] == REPORT_PREFIX_ELC
        && raw[1] == CMD_REQUEST
        && raw[2] == expected_subcmd
    {
        let mut out = [0u8; HIDAPI_REPORT_LEN];
        let n = raw.len().min(HIDAPI_REPORT_LEN - 1);
        out[1..1 + n].copy_from_slice(&raw[..n]);
        return Some(out);
    }
    None
}

pub struct AwElcController {
    transport: Arc<dyn HidTransport>,
    elc_config: Option<ElcConfig>,
    firmware_version: Option<(u8, u8, u8)>,
    pace_io: bool,
    last_write_at: Mutex<Option<Instant>>,
    last_stream_colors: Mutex<[Option<RgbColor>; MAX_ZONES]>,
    r14_cleanup_ran: AtomicBool,
}

impl AwElcController {
    pub fn open(api: &HidApi) -> Result<Self, String> {
        let info = api
            .device_list()
            .find(|dev| matches_aw_elc_info(dev))
            .ok_or_else(|| {
                format!(
                    "Confirmed AW-ELC device (VID 0x{VID_ALIENWARE:04X}, PID 0x{PID_AW_ELC:04X}) not found."
                )
            })?;

        let device = api.open_path(info.path()).map_err(|err| {
            format!(
                "Failed to open AW-ELC device ({err}). Close Alienware Command Center (AWCC), alienrgb-gui, or OpenRGB."
            )
        })?;

        Ok(Self::from_hid_device(device))
    }

    pub fn from_hid_device(device: HidDevice) -> Self {
        Self::from_transport(Arc::new(RealHidTransport::new(device)), true)
    }

    pub fn from_transport(transport: Arc<dyn HidTransport>, pace_io: bool) -> Self {
        Self::from_transport_with_platform_hint(transport, pace_io, None)
    }

    /// Initializes the AW-ELC controller; Aurora R14 input-buffer cleanup only runs if `platform_hint`
    /// or the queried platform ID identifies an Aurora R14 (never runs on Aurora R12 0x080C).
    pub fn from_transport_with_platform_hint(
        transport: Arc<dyn HidTransport>,
        pace_io: bool,
        platform_hint: Option<u16>,
    ) -> Self {
        let mut controller = Self {
            transport,
            elc_config: None,
            firmware_version: None,
            pace_io,
            last_write_at: Mutex::new(None),
            last_stream_colors: Mutex::new([None; MAX_ZONES]),
            r14_cleanup_ran: AtomicBool::new(false),
        };
        if is_r14_platform(platform_hint) {
            controller.flush_r14_input_buffer();
        }
        controller.elc_config = controller.query_elc_config(platform_hint);
        let effective_platform = controller
            .elc_config
            .map(|c| c.platform_id)
            .or(platform_hint);
        if is_r14_platform(effective_platform) {
            controller.flush_r14_input_buffer();
        }
        controller.firmware_version = controller.query_firmware_version(effective_platform);
        controller
    }

    pub fn elc_config(&self) -> Option<ElcConfig> {
        self.elc_config
    }

    pub fn firmware_version(&self) -> Option<(u8, u8, u8)> {
        self.firmware_version
    }

    pub fn r14_cleanup_ran(&self) -> bool {
        self.r14_cleanup_ran.load(Ordering::Relaxed)
    }

    pub fn detected_zone_count(&self) -> Option<u8> {
        self.elc_config
            .map(|c| c.zone_count)
            .filter(|&count| count > 0)
    }

    pub fn stream_packet_delay(&self) -> Duration {
        if self.detected_zone_count().unwrap_or(4) >= 3 {
            STREAM_PACKET_DELAY_4ZONE
        } else {
            STREAM_PACKET_DELAY_2ZONE
        }
    }

    /// On 4-zone controllers (FW v1.1.12), per-zone animated effects (`Wave`, `Flowing Gradient`,
    /// or distinct-color `Pulse`/`Morph`/`Spectrum`) stream via conservative dirty-zone `0x27`
    /// frames instead of multi-pair `0x23`/`0x24` writes into volatile `0xFFFF`.
    pub fn should_use_0x27_stream(&self, config: &LightingConfig) -> bool {
        if config.hardware_only_sync {
            return false;
        }
        if config.mode.is_software_streamed(&config.gradient) {
            return !config.link_zones;
        }
        let active = self.filter_supported_zones(&config.enabled_zone_ids());
        let zcount = active.len();
        if zcount <= 2 || config.link_zones {
            return false;
        }
        if config.mode == LightingMode::Gradient && config.gradient.style == GradientStyle::Flowing
        {
            return true;
        }
        if matches!(
            config.mode,
            LightingMode::Pulse | LightingMode::Morph | LightingMode::Spectrum
        ) {
            let c0 = config.colors[active[0] as usize];
            let c2_0 = config.colors2[active[0] as usize];
            let distinct = active
                .iter()
                .any(|&z| config.colors[z as usize] != c0 || config.colors2[z as usize] != c2_0);
            return distinct || config.mode == LightingMode::Spectrum;
        }
        false
    }

    fn filter_supported_zones(&self, zones: &[u8]) -> Vec<u8> {
        match self.detected_zone_count() {
            Some(max_zones) => zones.iter().copied().filter(|&z| z < max_zones).collect(),
            None => zones.to_vec(),
        }
    }

    /// Isolated Aurora R14 input cleanup guard (never invoked on Aurora R12 0x080C).
    fn flush_r14_input_buffer(&self) {
        self.r14_cleanup_ran.store(true, Ordering::Relaxed);
        let mut scratch = [0u8; HIDAPI_REPORT_LEN];
        let _ = self.transport.get_input_report(&mut scratch);
    }

    fn query_elc_config(&self, platform_hint: Option<u16>) -> Option<ElcConfig> {
        let reply = self.send_query_and_read(REQ_ELC_CONFIG, platform_hint)?;
        let platform_id = u16::from_be_bytes([reply[4], reply[5]]);
        let zone_count = reply[6].min(MAX_ZONES as u8);
        if zone_count > 0 {
            Some(ElcConfig {
                platform_id,
                zone_count,
            })
        } else {
            None
        }
    }

    fn query_firmware_version(&self, platform_hint: Option<u16>) -> Option<(u8, u8, u8)> {
        let reply = self.send_query_and_read(REQ_FIRMWARE_VERSION, platform_hint)?;
        Some((reply[4], reply[5], reply[6]))
    }

    fn send_query_and_read(
        &self,
        subcommand: u8,
        platform_hint: Option<u16>,
    ) -> Option<[u8; HIDAPI_REPORT_LEN]> {
        self.send_command(&AwElcCommand::Request { subcommand }, HW_PACKET_DELAY)
            .ok()?;

        if is_r14_platform(platform_hint) {
            self.r14_cleanup_ran.store(true, Ordering::Relaxed);
            for _ in 0..3 {
                let mut raw = [0u8; HIDAPI_REPORT_LEN];
                if self.transport.get_input_report(&mut raw).is_err() {
                    return None;
                }
                if let Some(clean) = cleanup_r14_input_reply(&raw, subcommand) {
                    return Some(clean);
                }
            }
            None
        } else {
            // Exact verbatim Aurora R12 read path: single get_input_report read when idle.
            let mut reply = [0u8; HIDAPI_REPORT_LEN];
            if self.transport.get_input_report(&mut reply).is_err() {
                return None;
            }
            if reply[1] == REPORT_PREFIX_ELC && reply[2] == CMD_REQUEST && reply[3] == subcommand {
                Some(reply)
            } else {
                None
            }
        }
    }

    pub fn send_command(&self, cmd: &AwElcCommand, delay: Duration) -> Result<(), String> {
        if self.pace_io
            && let Some(prev) = *self.last_write_at.lock().unwrap()
        {
            let elapsed = prev.elapsed();
            if elapsed < delay {
                thread::sleep(delay - elapsed);
            }
        }
        let report = cmd.to_hid_report();
        // Strictly use send_output_report (via write_output_report) ONLY; never send feature reports.
        self.transport
            .write_output_report(&report)
            .map_err(|output_err| {
                format!("HID output report send failed for {cmd:?}: {output_err}")
            })?;
        *self.last_write_at.lock().unwrap() = Some(Instant::now());
        if self.pace_io && !delay.is_zero() {
            thread::sleep(delay);
        }
        Ok(())
    }

    pub fn all_detected_zone_ids(&self) -> Vec<u8> {
        let count = self.detected_zone_count().unwrap_or(MAX_ZONES as u8);
        (0..count).collect()
    }

    pub fn apply_dim(&self, dim_percent: u8, zones: &[u8]) -> Result<(), String> {
        let valid_zones = self.filter_supported_zones(zones);
        if valid_zones.is_empty() {
            return Ok(());
        }
        for chunk in valid_zones.chunks(25) {
            self.send_command(
                &AwElcCommand::Dim {
                    dim_percent,
                    zones: chunk.to_vec(),
                },
                HW_PACKET_DELAY,
            )?;
        }
        Ok(())
    }

    pub fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        let zones = self.all_detected_zone_ids();
        self.apply_dim(dim_percent, &zones)
    }

    /// Builds the 5-command AC-Power slot 0x005C rebind sequence strictly bound to Zone 0
    /// with `loop = 0` (`0x00`) and `1 ms` static duration (`0x00 0x01`).
    pub fn build_rebind_power_slot_sequence(power_color: RgbColor) -> Vec<AwElcCommand> {
        vec![
            AwElcCommand::PowerAnim {
                subcommand: ANIM_REMOVE,
                slot: POWER_AC_ON_SLOT,
            },
            AwElcCommand::PowerAnim {
                subcommand: ANIM_NEW,
                slot: POWER_AC_ON_SLOT,
            },
            AwElcCommand::SelectZones {
                loop_anim: false,
                zones: vec![ZONE_POWER],
            },
            AwElcCommand::AddActions {
                actions: vec![HardwareAction {
                    mode: HW_MODE_COLOR,
                    duration_ms: 1,
                    tempo: STATIC_TEMPO,
                    color: power_color,
                }],
            },
            AwElcCommand::PowerAnim {
                subcommand: ANIM_FINISH_SAVE,
                slot: POWER_AC_ON_SLOT,
            },
        ]
    }

    pub fn rebind_power_slot_to_zone0(&self, power_color: RgbColor) -> Result<(), String> {
        if !self.capabilities().supports_power_slot_fix {
            return Err(
                "Power slot rebind (0x22) is locked on unverified AW-ELC platforms.".to_string(),
            );
        }
        self.send_command(&AwElcCommand::reset_volatile(), NVM_SAVE_DELAY)?;
        let cmds = Self::build_rebind_power_slot_sequence(power_color);
        for (idx, cmd) in cmds.iter().enumerate() {
            let delay = if idx + 1 == cmds.len() {
                NVM_FINISH_DELAY
            } else {
                NVM_SAVE_DELAY
            };
            self.send_command(cmd, delay)?;
        }
        Ok(())
    }

    /// Restores a clean, valid single-pair Alienware Blue default across `0..zone_count` in NVM
    /// slot `0x0061` and rebinds AC-power slot `0x005C` to non-looping Zone 0 (`loop = 0`, `1 ms`).
    /// Never leaves `0x0061` empty on FW `v1.1.12`.
    pub fn reset_hardware_state(&self, _power_color: RgbColor) -> Result<(), String> {
        if !self.capabilities().supports_nvm_save {
            return Err("Hardware NVM reset is locked on unverified AW-ELC platforms.".to_string());
        }
        if self.capabilities().supports_power_slot_fix {
            self.rebind_power_slot_to_zone0(RgbColor::ALIENWARE_BLUE)?;
        }
        let all_zones = self.all_detected_zone_ids();
        self.send_command(&AwElcCommand::reset_volatile(), NVM_SAVE_DELAY)?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_REMOVE,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_NEW,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::SelectZones {
                loop_anim: true,
                zones: all_zones.clone(),
            },
            NVM_SAVE_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::AddActions {
                actions: vec![HardwareAction {
                    mode: HW_MODE_COLOR,
                    duration_ms: STATIC_DURATION_MS,
                    tempo: STATIC_TEMPO,
                    color: RgbColor::ALIENWARE_BLUE,
                }],
            },
            NVM_SAVE_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_FINISH_SAVE,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_FINISH_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_SET_DEFAULT,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;
        self.apply_dim(0, &all_zones)?;
        Ok(())
    }

    /// Sets static colors via AW-ELC APIv4 direct `0x27` (`SetOneColor`) inside volatile edit mode.
    pub fn set_zones_direct_color(
        &self,
        zone_colors: &[(u8, RgbColor)],
        dim_percent: u8,
        delay: Duration,
    ) -> Result<(), String> {
        let max_zones = self.detected_zone_count();
        let filtered: Vec<(u8, RgbColor)> = zone_colors
            .iter()
            .copied()
            .filter(|&(z, _)| max_zones.is_none_or(|m| z < m))
            .collect();
        if filtered.is_empty() {
            return Ok(());
        }

        self.send_command(&AwElcCommand::reset_volatile(), delay)?;
        self.send_command(&AwElcCommand::start_volatile(), delay)?;

        for &(zone, color) in &filtered {
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color,
                    zones: vec![zone],
                },
                delay,
            )?;
        }

        let active_ids: Vec<u8> = filtered.iter().map(|&(z, _)| z).collect();
        let disabled_ids: Vec<u8> = self
            .all_detected_zone_ids()
            .into_iter()
            .filter(|z| !active_ids.contains(z))
            .collect();
        if !disabled_ids.is_empty() {
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color: RgbColor::BLACK,
                    zones: disabled_ids.clone(),
                },
                delay,
            )?;
            self.apply_dim(100, &disabled_ids)?;
        }
        self.apply_dim(dim_percent, &active_ids)?;
        Ok(())
    }

    /// Flashes a single zone via `0x21 00 04 FF FF -> 0x21 00 01 FF FF -> 0x26 Dim -> 0x27 SetOneColor`.
    pub fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        let all_zones = self.all_detected_zone_ids();
        let max_zones = self.detected_zone_count().unwrap_or(MAX_ZONES as u8);
        if zone >= max_zones {
            return Err(format!(
                "Zone {zone} is outside this controller's {max_zones} supported hardware channel(s)."
            ));
        }

        self.send_command(&AwElcCommand::reset_volatile(), HW_PACKET_DELAY)?;
        self.send_command(&AwElcCommand::start_volatile(), HW_PACKET_DELAY)?;
        self.apply_dim(0, &all_zones)?;

        let other_zones: Vec<u8> = all_zones.into_iter().filter(|&z| z != zone).collect();
        if !other_zones.is_empty() {
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color: RgbColor::BLACK,
                    zones: other_zones,
                },
                HW_PACKET_DELAY,
            )?;
        }

        self.send_command(
            &AwElcCommand::SetOneColor {
                color,
                zones: vec![zone],
            },
            HW_PACKET_DELAY,
        )?;
        Ok(())
    }

    /// Sends Static & Spatial Gradient via direct `0x27`, native effects via `0x23`/`0x24`,
    /// or hardware Dim `100%` for `Off`. Coalesces shared-color `0x23` zones to cut traffic.
    pub fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String> {
        let active_ids = self.filter_supported_zones(&config.enabled_zone_ids());
        if config.mode == LightingMode::Off || active_ids.is_empty() {
            return self.apply_dim_all_zones(100);
        }

        let is_static_direct = config.mode == LightingMode::Static
            || (config.mode == LightingMode::Gradient
                && config.gradient.style == GradientStyle::Spatial);

        if is_static_direct {
            let frame = config.compute_frame_colors(0.0, false);
            let pairs: Vec<(u8, RgbColor)> = active_ids
                .iter()
                .map(|&z| {
                    let color = if config.mode == LightingMode::Static {
                        config.colors[z as usize]
                    } else {
                        frame[z as usize]
                    };
                    (z, color)
                })
                .collect();
            return self.set_zones_direct_color(
                &pairs,
                config.hardware_dim_percent(),
                DIRECT_STATIC_DELAY,
            );
        }

        // Coalesce zones whose action lists are identical into a single SelectZones (0x23) batch.
        // In Hardware-Only Sync Mode, always coalesce all active zones to 1 smooth hardware pair.
        let mut grouped: Vec<(Vec<u8>, Vec<HardwareAction>)> = Vec::new();
        if config.hardware_only_sync {
            let primary_actions = config.hardware_actions_for_zone(active_ids[0] as usize, false);
            grouped.push((active_ids.clone(), primary_actions));
        } else {
            for &zone in &active_ids {
                let actions = config.hardware_actions_for_zone(zone as usize, false);
                if let Some((zones, _)) = grouped.iter_mut().find(|(_, a)| *a == actions) {
                    zones.push(zone);
                } else {
                    grouped.push((vec![zone], actions));
                }
            }
        }

        // Never emit multi-pair `0x23`/`0x24` into volatile 0xFFFF on 3+/4-zone FW v1.1.12;
        // fallback cleanly to a single `0x27` snapshot when zones do not coalesce into 1 pair.
        if grouped.len() > 1 && self.detected_zone_count().unwrap_or(0) >= 3 {
            self.begin_stream_mode(config)?;
            return self.apply_stream_frame(config, 0.0);
        }

        self.send_command(&AwElcCommand::reset_volatile(), HW_PACKET_DELAY)?;
        self.send_command(&AwElcCommand::start_volatile(), HW_PACKET_DELAY)?;

        for (zones, actions) in grouped {
            if zones.len() == 1 {
                self.send_command(
                    &AwElcCommand::SelectZone { zone: zones[0] },
                    HW_PACKET_DELAY,
                )?;
            } else {
                self.send_command(
                    &AwElcCommand::SelectZones {
                        loop_anim: true,
                        zones,
                    },
                    HW_PACKET_DELAY,
                )?;
            }
            for chunk in actions.chunks(3) {
                self.send_command(
                    &AwElcCommand::AddActions {
                        actions: chunk.to_vec(),
                    },
                    HW_PACKET_DELAY,
                )?;
            }
        }

        self.send_command(&AwElcCommand::execute_volatile(), HW_FINISH_DELAY)?;
        self.apply_dim(config.hardware_dim_percent(), &active_ids)?;

        let disabled_ids: Vec<u8> = self
            .all_detected_zone_ids()
            .into_iter()
            .filter(|z| !active_ids.contains(z))
            .collect();
        if !disabled_ids.is_empty() {
            self.apply_dim(100, &disabled_ids)?;
        }
        Ok(())
    }

    /// Enters volatile edit mode once (`0x21 00 04 FF FF` -> `0x21 00 01 FF FF`), disables unused zones,
    /// clears dirty-zone cache, and applies `0x26` hardware brightness once across `0..zone_count`.
    pub fn begin_stream_mode(&self, config: &LightingConfig) -> Result<(), String> {
        *self.last_stream_colors.lock().unwrap() = [None; MAX_ZONES];
        let pkt_delay = self.stream_packet_delay();
        self.send_command(&AwElcCommand::reset_volatile(), HW_PACKET_DELAY)?;
        self.send_command(&AwElcCommand::start_volatile(), HW_PACKET_DELAY)?;
        self.apply_dim_all_zones(config.hardware_dim_percent())?;

        let all = self.all_detected_zone_ids();
        let disabled: Vec<u8> = all
            .into_iter()
            .filter(|&z| !config.enabled.get(z as usize).copied().unwrap_or(false))
            .collect();
        if !disabled.is_empty() {
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color: RgbColor::BLACK,
                    zones: disabled,
                },
                pkt_delay,
            )?;
        }
        Ok(())
    }

    /// Streams ONLY dirty zones using write-only `0x27` (`SetOneColor`), never sending `0x21`/`0x23`/`0x24`.
    pub fn apply_stream_frame(
        &self,
        config: &LightingConfig,
        elapsed_secs: f32,
    ) -> Result<(), String> {
        let pkt_delay = self.stream_packet_delay();
        let max_zones = self.detected_zone_count();
        let pairs: Vec<(u8, RgbColor)> = config
            .active_stream_colors(elapsed_secs)
            .into_iter()
            .filter(|&(z, _)| max_zones.is_none_or(|m| z < m))
            .collect();
        if pairs.is_empty() {
            return Ok(());
        }

        let mut cache = self.last_stream_colors.lock().unwrap();
        let dirty: Vec<(u8, RgbColor)> = pairs
            .into_iter()
            .filter(|&(z, color)| cache.get(z as usize).copied().flatten() != Some(color))
            .collect();
        if dirty.is_empty() {
            return Ok(());
        }

        if config.link_zones {
            let color = dirty[0].1;
            let same_color = dirty.iter().all(|&(_, c)| c == color);
            if same_color {
                let zones: Vec<u8> = dirty.iter().map(|&(z, _)| z).collect();
                self.send_command(&AwElcCommand::SetOneColor { color, zones }, pkt_delay)?;
                for &(z, c) in &dirty {
                    if let Some(slot) = cache.get_mut(z as usize) {
                        *slot = Some(c);
                    }
                }
                return Ok(());
            }
        }

        for (zone, color) in dirty {
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color,
                    zones: vec![zone],
                },
                pkt_delay,
            )?;
            if let Some(slot) = cache.get_mut(zone as usize) {
                *slot = Some(color);
            }
        }
        Ok(())
    }

    /// Streams one smooth chassis pass via write-only `0x27` (`SetOneColor`) at `25 ms`/packet,
    /// sampling `start_time.elapsed()` fresh before each zone so color flows continuously across
    /// all active zones (~10 FPS on 4 zones, up to 15 FPS on 2 zones) with zero double-sleeping.
    pub fn apply_stream_frame_live(
        &self,
        config: &LightingConfig,
        start_time: Instant,
    ) -> Result<(), String> {
        let pkt_delay = self.stream_packet_delay();
        let active_ids = self.filter_supported_zones(&config.enabled_zone_ids());
        let mut cache = self.last_stream_colors.lock().unwrap();
        for z in active_ids {
            let elapsed = start_time.elapsed().as_secs_f32();
            let color = config.compute_frame_colors(elapsed, false)[z as usize];
            if cache.get(z as usize).copied().flatten() == Some(color) {
                continue;
            }
            self.send_command(
                &AwElcCommand::SetOneColor {
                    color,
                    zones: vec![z],
                },
                pkt_delay,
            )?;
            if let Some(slot) = cache.get_mut(z as usize) {
                *slot = Some(color);
            }
        }
        Ok(())
    }

    pub fn save_to_hardware(&self, config: &LightingConfig) -> Result<(), String> {
        if !self.capabilities().supports_nvm_save {
            return Err("Hardware NVM save is locked on unverified AW-ELC platforms.".to_string());
        }
        let active_ids = self.filter_supported_zones(&config.enabled_zone_ids());
        let target_ids = if active_ids.is_empty() {
            self.filter_supported_zones(&[ZONE_POWER, ZONE_RING])
        } else {
            active_ids
        };

        // Ensure AC-power slot 0x005C is strictly non-looping Zone 0 so Zone 3 never strobes.
        if self.capabilities().supports_power_slot_fix {
            self.rebind_power_slot_to_zone0(config.colors[ZONE_POWER as usize])?;
        }

        self.send_command(&AwElcCommand::reset_volatile(), NVM_SAVE_DELAY)?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_REMOVE,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_NEW,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;

        let mut grouped: Vec<(Vec<u8>, Vec<HardwareAction>)> = Vec::new();
        if config.hardware_only_sync && !target_ids.is_empty() {
            let actions = config.hardware_actions_for_zone(target_ids[0] as usize, true);
            grouped.push((target_ids.clone(), actions));
        } else {
            for &zone in &target_ids {
                let actions = config.hardware_actions_for_zone(zone as usize, true);
                if let Some((zones, _)) = grouped.iter_mut().find(|(_, a)| *a == actions) {
                    zones.push(zone);
                } else {
                    grouped.push((vec![zone], actions));
                }
            }
        }

        for (zones, actions) in grouped {
            self.send_command(
                &AwElcCommand::SelectZones {
                    loop_anim: true,
                    zones,
                },
                NVM_SAVE_DELAY,
            )?;
            for chunk in actions.chunks(3) {
                self.send_command(
                    &AwElcCommand::AddActions {
                        actions: chunk.to_vec(),
                    },
                    NVM_SAVE_DELAY,
                )?;
            }
        }

        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_FINISH_SAVE,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_FINISH_DELAY,
        )?;
        self.send_command(
            &AwElcCommand::UserAnim {
                subcommand: ANIM_SET_DEFAULT,
                slot: NVM_DEFAULT_SLOT,
            },
            NVM_SAVE_DELAY,
        )?;
        self.apply_dim_all_zones(config.hardware_dim_percent())?;
        Ok(())
    }
}

impl LightingBackend for AwElcController {
    fn capabilities(&self) -> LightingCapabilities {
        let platform_id = self.elc_config.map(|c| c.platform_id);
        let max_zones = self
            .detected_zone_count()
            .unwrap_or(MAX_ZONES as u8)
            .min(MAX_ZONES as u8);
        let is_r14 = is_r14_platform(platform_id);
        let known_fw = matches!(self.firmware_version, None | Some((1, _, _)));
        let is_r12_verified = matches!(platform_id, None | Some(PLATFORM_AURORA_R12)) && known_fw;
        let verification_status = if is_r12_verified {
            VerificationStatus::Verified
        } else {
            VerificationStatus::Experimental
        };
        let device_profile = if is_r14 {
            "Aurora R14".to_string()
        } else if matches!(platform_id, None | Some(PLATFORM_AURORA_R12)) {
            "Aurora R12".to_string()
        } else {
            format!("Alienware AW-ELC (0x{:04X})", platform_id.unwrap_or(0))
        };

        LightingCapabilities {
            api_version: ApiVersion::ApiV4,
            device_profile,
            verification_status,
            vid_pid: Some((VID_ALIENWARE, PID_AW_ELC)),
            max_zones,
            supports_per_zone_effects: true,
            supports_hw_brightness: true,
            supports_hw_off: true,
            supports_nvm_save: is_r12_verified,
            supports_power_slot_fix: is_r12_verified,
        }
    }

    fn elc_config(&self) -> Option<ElcConfig> {
        self.elc_config()
    }

    fn firmware_version(&self) -> Option<(u8, u8, u8)> {
        self.firmware_version()
    }

    fn uses_stream_engine(&self, config: &LightingConfig) -> bool {
        self.should_use_0x27_stream(config)
    }

    fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String> {
        AwElcController::apply_hardware_config(self, config)
    }

    fn begin_stream_mode(&self, config: &LightingConfig) -> Result<(), String> {
        AwElcController::begin_stream_mode(self, config)
    }

    fn apply_stream_frame(&self, config: &LightingConfig, elapsed_secs: f32) -> Result<(), String> {
        AwElcController::apply_stream_frame(self, config, elapsed_secs)
    }

    fn apply_stream_frame_live(
        &self,
        config: &LightingConfig,
        start_time: Instant,
    ) -> Result<(), String> {
        AwElcController::apply_stream_frame_live(self, config, start_time)
    }

    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        AwElcController::apply_dim_all_zones(self, dim_percent)
    }

    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        AwElcController::set_test_zone_color(self, zone, color)
    }

    fn save_to_hardware(&self, config: &LightingConfig) -> Result<(), String> {
        AwElcController::save_to_hardware(self, config)
    }

    fn reset_hardware_state(&self, power_color: RgbColor) -> Result<(), String> {
        AwElcController::reset_hardware_state(self, power_color)
    }

    fn rebind_power_slot_to_zone0(&self, power_color: RgbColor) -> Result<(), String> {
        AwElcController::rebind_power_slot_to_zone0(self, power_color)
    }
}
