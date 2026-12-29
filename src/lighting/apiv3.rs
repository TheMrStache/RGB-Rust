use super::{
    ApiVersion, HidTransport, LightingBackend, LightingCapabilities, LightingConfig, LightingMode,
    RealHidTransport, RgbColor, VerificationStatus,
};
use hidapi::HidDevice;
use std::sync::Arc;

/// APIv3 controllers (Alienware 17 R5) use 12-byte HID reports.
pub const APIV3_REPORT_LEN: usize = 12;

const REPORT_PREFIX_V3: u8 = 0x02;
const OP_V3_RESET: u8 = 0x07;
const OP_V3_SET_COLOR: u8 = 0x01;
const OP_V3_EXEC: u8 = 0x05;

pub struct ApiV3Controller {
    transport: Arc<dyn HidTransport>,
    vid: u16,
    pid: u16,
}

impl ApiV3Controller {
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

    pub fn build_reset_report() -> [u8; APIV3_REPORT_LEN] {
        let mut buf = [0u8; APIV3_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V3;
        buf[2] = OP_V3_RESET;
        buf[3] = 0x04;
        buf
    }

    pub fn build_set_color_report(zone_mask: u32, color: RgbColor) -> [u8; APIV3_REPORT_LEN] {
        let mut buf = [0u8; APIV3_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V3;
        buf[2] = OP_V3_SET_COLOR;
        let bytes = zone_mask.to_be_bytes();
        buf[3] = bytes[1];
        buf[4] = bytes[2];
        buf[5] = bytes[3];
        buf[6] = color.r;
        buf[7] = color.g;
        buf[8] = color.b;
        buf
    }

    pub fn build_execute_report() -> [u8; APIV3_REPORT_LEN] {
        let mut buf = [0u8; APIV3_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V3;
        buf[2] = OP_V3_EXEC;
        buf
    }
}

impl LightingBackend for ApiV3Controller {
    fn capabilities(&self) -> LightingCapabilities {
        LightingCapabilities {
            api_version: ApiVersion::ApiV3,
            device_profile: format!("Alienware 17 R5 / APIv3 (PID 0x{:04X})", self.pid),
            verification_status: VerificationStatus::Experimental,
            vid_pid: Some((self.vid, self.pid)),
            max_zones: 4,
            supports_per_zone_effects: true,
            supports_hw_brightness: false,
            supports_hw_off: true,
            supports_nvm_save: false,
            supports_power_slot_fix: false,
        }
    }

    fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String> {
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        let bright = (config.brightness.min(100) as f32) / 100.0;
        for z in 0..4usize {
            let color = if config.mode == LightingMode::Off || !config.enabled[z] {
                RgbColor::BLACK
            } else {
                config.colors[z].scale(bright)
            };
            let mask = 1u32 << z;
            self.transport
                .write_output_report(&Self::build_set_color_report(mask, color))?;
        }
        self.transport
            .write_output_report(&Self::build_execute_report())
    }

    fn begin_stream_mode(&self, _config: &LightingConfig) -> Result<(), String> {
        Ok(())
    }

    fn apply_stream_frame(&self, config: &LightingConfig, elapsed_secs: f32) -> Result<(), String> {
        let frame = config.compute_frame_colors(elapsed_secs, true);
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        for (z, &color) in frame.iter().take(4).enumerate() {
            let mask = 1u32 << z;
            self.transport
                .write_output_report(&Self::build_set_color_report(mask, color))?;
        }
        self.transport
            .write_output_report(&Self::build_execute_report())
    }

    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        let factor = 1.0 - (dim_percent.min(100) as f32 / 100.0);
        let c = RgbColor::ALIENWARE_BLUE.scale(factor);
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        self.transport
            .write_output_report(&Self::build_set_color_report(0x0F, c))?;
        self.transport
            .write_output_report(&Self::build_execute_report())
    }

    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        if zone >= 4 {
            return Err(format!("Zone {zone} exceeds APIv3 range (0..4)."));
        }
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        self.transport
            .write_output_report(&Self::build_set_color_report(1u32 << zone, color))?;
        self.transport
            .write_output_report(&Self::build_execute_report())
    }
}
