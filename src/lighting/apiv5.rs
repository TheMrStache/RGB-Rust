use super::{
    ApiVersion, HidTransport, LightingBackend, LightingCapabilities, LightingConfig, LightingMode,
    RealHidTransport, RgbColor, VerificationStatus,
};
use hidapi::HidDevice;
use std::sync::Arc;

/// APIv5 controllers (m15/m17, x15 R2, x17 R2, Area-51m R2, Dell G-series) use 64-byte Feature reports.
pub const AW_ELC_V5_REPORT_LEN: usize = 64;
pub const HIDAPI_V5_REPORT_LEN: usize = AW_ELC_V5_REPORT_LEN + 1;

const REPORT_PREFIX_V5: u8 = 0x03;
const CMD_V5_EFFECT: u8 = 0x24;
const CMD_V5_DIM: u8 = 0x26;
const CMD_V5_DIRECT: u8 = 0x27;

pub struct ApiV5Controller {
    transport: Arc<dyn HidTransport>,
    vid: u16,
    pid: u16,
}

impl ApiV5Controller {
    pub fn from_hid_device(device: HidDevice, vid: u16, pid: u16) -> Self {
        Self::from_transport(Arc::new(RealHidTransport::new(device)), vid, pid)
    }

    pub fn from_transport(transport: Arc<dyn HidTransport>, vid: u16, pid: u16) -> Self {
        Self {
            transport,
            vid,
            pid,
        }
    }

    pub fn build_direct_feature_report(
        color: RgbColor,
        zones: &[u8],
    ) -> [u8; HIDAPI_V5_REPORT_LEN] {
        let mut buf = [0u8; HIDAPI_V5_REPORT_LEN];
        let count = zones.len().min(48);
        buf[1] = REPORT_PREFIX_V5;
        buf[2] = CMD_V5_DIRECT;
        buf[3] = color.r;
        buf[4] = color.g;
        buf[5] = color.b;
        buf[6] = 0x00;
        buf[7] = count as u8;
        for (i, &z) in zones.iter().take(count).enumerate() {
            buf[8 + i] = z;
        }
        buf
    }

    pub fn build_dim_feature_report(dim_percent: u8, zones: &[u8]) -> [u8; HIDAPI_V5_REPORT_LEN] {
        let mut buf = [0u8; HIDAPI_V5_REPORT_LEN];
        let count = zones.len().min(48);
        buf[1] = REPORT_PREFIX_V5;
        buf[2] = CMD_V5_DIM;
        buf[3] = dim_percent.min(100);
        buf[4] = 0x00;
        buf[5] = count as u8;
        for (i, &z) in zones.iter().take(count).enumerate() {
            buf[6 + i] = z;
        }
        buf
    }

    pub fn build_global_effect_report(
        mode_byte: u8,
        duration_ms: u16,
        tempo: u16,
        color: RgbColor,
    ) -> [u8; HIDAPI_V5_REPORT_LEN] {
        let mut buf = [0u8; HIDAPI_V5_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V5;
        buf[2] = CMD_V5_EFFECT;
        buf[3] = mode_byte;
        buf[4] = (duration_ms >> 8) as u8;
        buf[5] = (duration_ms & 0xFF) as u8;
        buf[6] = (tempo >> 8) as u8;
        buf[7] = (tempo & 0xFF) as u8;
        buf[8] = color.r;
        buf[9] = color.g;
        buf[10] = color.b;
        buf
    }

    fn send_feature(&self, report: &[u8; HIDAPI_V5_REPORT_LEN]) -> Result<(), String> {
        self.transport.write_feature_report(report)
    }
}

impl LightingBackend for ApiV5Controller {
    fn capabilities(&self) -> LightingCapabilities {
        LightingCapabilities {
            api_version: ApiVersion::ApiV5,
            device_profile: format!("Alienware Per-Key Laptop (PID 0x{:04X})", self.pid),
            verification_status: VerificationStatus::Experimental,
            vid_pid: Some((self.vid, self.pid)),
            max_zones: 4,
            supports_per_zone_effects: false,
            supports_hw_brightness: true,
            supports_hw_off: true,
            supports_nvm_save: false,
            supports_power_slot_fix: false,
        }
    }

    fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String> {
        let zones: Vec<u8> = config
            .enabled_zone_ids()
            .into_iter()
            .filter(|&z| z < 4)
            .collect();
        if config.mode == LightingMode::Off || zones.is_empty() {
            return self.apply_dim_all_zones(100);
        }

        let primary = config.colors[zones[0] as usize];
        match config.mode {
            LightingMode::Pulse => {
                let r = Self::build_global_effect_report(
                    0x01,
                    config.hardware_duration_ms(),
                    config.hardware_tempo(),
                    primary,
                );
                self.send_feature(&r)?;
            }
            LightingMode::Morph => {
                let r = Self::build_global_effect_report(
                    0x02,
                    config.hardware_duration_ms(),
                    config.hardware_tempo(),
                    primary,
                );
                self.send_feature(&r)?;
            }
            _ => {
                let r = Self::build_direct_feature_report(primary, &zones);
                self.send_feature(&r)?;
            }
        }
        let dim = Self::build_dim_feature_report(config.hardware_dim_percent(), &zones);
        self.send_feature(&dim)
    }

    fn begin_stream_mode(&self, config: &LightingConfig) -> Result<(), String> {
        self.apply_dim_all_zones(config.hardware_dim_percent())
    }

    fn apply_stream_frame(&self, config: &LightingConfig, elapsed_secs: f32) -> Result<(), String> {
        let colors = config.active_stream_colors(elapsed_secs);
        let zones: Vec<u8> = colors.iter().map(|&(z, _)| z).filter(|&z| z < 4).collect();
        let primary = colors.first().map(|&(_, c)| c).unwrap_or(RgbColor::BLACK);
        if zones.is_empty() {
            return Ok(());
        }
        let report = Self::build_direct_feature_report(primary, &zones);
        self.send_feature(&report)
    }

    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        let report = Self::build_dim_feature_report(dim_percent, &[0, 1, 2, 3]);
        self.send_feature(&report)
    }

    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        if zone >= 4 {
            return Err(format!(
                "Zone {zone} exceeds APIv5 default zone range (0..4)."
            ));
        }
        let report = Self::build_direct_feature_report(color, &[zone]);
        self.send_feature(&report)
    }
}
