use super::{
    ApiVersion, HidTransport, LightingBackend, LightingCapabilities, LightingConfig, LightingMode,
    RealHidTransport, RgbColor, VerificationStatus,
};
use hidapi::HidDevice;
use std::sync::Arc;

/// APIv2 controllers (M14x, 13 R2, 15 R2) use 9-byte HID reports with 4-bit color channels (0..15).
pub const APIV2_REPORT_LEN: usize = 9;

const REPORT_PREFIX_V2: u8 = 0x02;
const OP_V2_RESET: u8 = 0x07;
const OP_V2_SET_STATIC: u8 = 0x03;
const OP_V2_LOOP_EXEC: u8 = 0x05;

pub struct ApiV2Controller {
    transport: Arc<dyn HidTransport>,
    vid: u16,
    pid: u16,
}

impl ApiV2Controller {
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

    /// Downscales 8-bit RGB channels into 4-bit nibbles (0..15): `(R4<<4)|G4, B4<<4`.
    pub fn downscale_rgb_4bit(color: RgbColor) -> (u8, u8) {
        let r4 = (color.r >> 4) & 0x0F;
        let g4 = (color.g >> 4) & 0x0F;
        let b4 = (color.b >> 4) & 0x0F;
        ((r4 << 4) | g4, b4 << 4)
    }

    pub fn build_reset_report() -> [u8; APIV2_REPORT_LEN] {
        let mut buf = [0u8; APIV2_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V2;
        buf[2] = OP_V2_RESET;
        buf[3] = 0x04;
        buf
    }

    pub fn build_set_color_report(zone_mask: u16, color: RgbColor) -> [u8; APIV2_REPORT_LEN] {
        let mut buf = [0u8; APIV2_REPORT_LEN];
        let (rg, b_hi) = Self::downscale_rgb_4bit(color);
        buf[1] = REPORT_PREFIX_V2;
        buf[2] = OP_V2_SET_STATIC;
        buf[3] = 0x01;
        buf[4] = (zone_mask >> 8) as u8;
        buf[5] = (zone_mask & 0xFF) as u8;
        buf[6] = rg;
        buf[7] = b_hi;
        buf
    }

    pub fn build_execute_report() -> [u8; APIV2_REPORT_LEN] {
        let mut buf = [0u8; APIV2_REPORT_LEN];
        buf[1] = REPORT_PREFIX_V2;
        buf[2] = OP_V2_LOOP_EXEC;
        buf
    }
}

impl LightingBackend for ApiV2Controller {
    fn capabilities(&self) -> LightingCapabilities {
        LightingCapabilities {
            api_version: ApiVersion::ApiV2,
            device_profile: format!("Alienware Legacy 4-bit (PID 0x{:04X})", self.pid),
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
            self.transport
                .write_output_report(&Self::build_set_color_report(1u16 << z, color))?;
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
            self.transport
                .write_output_report(&Self::build_set_color_report(1u16 << z, color))?;
        }
        self.transport
            .write_output_report(&Self::build_execute_report())
    }

    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        let factor = 1.0 - (dim_percent.min(100) as f32 / 100.0);
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        self.transport
            .write_output_report(&Self::build_set_color_report(
                0x0F,
                RgbColor::ALIENWARE_BLUE.scale(factor),
            ))?;
        self.transport
            .write_output_report(&Self::build_execute_report())
    }

    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        if zone >= 4 {
            return Err(format!("Zone {zone} exceeds APIv2 range (0..4)."));
        }
        self.transport
            .write_output_report(&Self::build_reset_report())?;
        self.transport
            .write_output_report(&Self::build_set_color_report(1u16 << zone, color))?;
        self.transport
            .write_output_report(&Self::build_execute_report())
    }
}
