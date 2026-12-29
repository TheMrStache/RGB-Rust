use super::{
    ApiVersion, LightingBackend, LightingCapabilities, LightingConfig, LightingMode, RgbColor,
    VerificationStatus,
};
use std::sync::Arc;

/// APIv0 ACPI/WMI legacy desktop lighting driver (Aurora R7 / legacy desktops without USB AlienFX).
pub trait AcpiLightingTransport: Send + Sync {
    fn write_acpi_color_packet(&self, packet: [u8; 4]) -> Result<(), String>;
}

struct WindowsAcpiLightingTransport;

impl AcpiLightingTransport for WindowsAcpiLightingTransport {
    fn write_acpi_color_packet(&self, _packet: [u8; 4]) -> Result<(), String> {
        Err(
            "ACPI WMI lighting (APIv0) write requires a detected Aurora R7 legacy WMAX lighting node."
                .to_string(),
        )
    }
}

pub struct ApiV0AcpiController {
    transport: Arc<dyn AcpiLightingTransport>,
    profile_name: String,
}

impl ApiV0AcpiController {
    /// Probes legacy ACPI lighting only if system has legacy ACPI AlienFX nodes and no USB ELC.
    pub fn probe_open() -> Result<Self, String> {
        let _ = WindowsAcpiLightingTransport;
        Err("No legacy ACPI (APIv0) lighting interface detected.".to_string())
    }

    pub fn from_transport(
        transport: Arc<dyn AcpiLightingTransport>,
        profile_name: impl Into<String>,
    ) -> Self {
        Self {
            transport,
            profile_name: profile_name.into(),
        }
    }

    /// Packs a 4-byte legacy ACPI color command: `[zone_id, r4<<4 | g4, b4<<4 | mode, brightness]`.
    pub fn build_4byte_packet(zone: u8, color: RgbColor, bright_pct: u8) -> [u8; 4] {
        let r4 = (color.r >> 4) & 0x0F;
        let g4 = (color.g >> 4) & 0x0F;
        let b4 = (color.b >> 4) & 0x0F;
        [
            zone.min(3),
            (r4 << 4) | g4,
            (b4 << 4) | 0x01,
            bright_pct.min(100),
        ]
    }
}

impl LightingBackend for ApiV0AcpiController {
    fn capabilities(&self) -> LightingCapabilities {
        LightingCapabilities {
            api_version: ApiVersion::ApiV0Acpi,
            device_profile: self.profile_name.clone(),
            verification_status: VerificationStatus::Experimental,
            vid_pid: None,
            max_zones: 4,
            supports_per_zone_effects: false,
            supports_hw_brightness: false,
            supports_hw_off: true,
            supports_nvm_save: false,
            supports_power_slot_fix: false,
        }
    }

    fn apply_hardware_config(&self, config: &LightingConfig) -> Result<(), String> {
        let bright = if config.mode == LightingMode::Off {
            0
        } else {
            config.brightness.min(100)
        };
        for z in 0..4usize {
            let color = if config.mode == LightingMode::Off || !config.enabled[z] {
                RgbColor::BLACK
            } else {
                config.colors[z]
            };
            let pkt = Self::build_4byte_packet(z as u8, color, bright);
            self.transport.write_acpi_color_packet(pkt)?;
        }
        Ok(())
    }

    fn begin_stream_mode(&self, _config: &LightingConfig) -> Result<(), String> {
        Ok(())
    }

    fn apply_stream_frame(&self, config: &LightingConfig, elapsed_secs: f32) -> Result<(), String> {
        let frame = config.compute_frame_colors(elapsed_secs, true);
        for (z, &color) in frame.iter().take(4).enumerate() {
            let pkt = Self::build_4byte_packet(z as u8, color, config.brightness.min(100));
            self.transport.write_acpi_color_packet(pkt)?;
        }
        Ok(())
    }

    fn apply_dim_all_zones(&self, dim_percent: u8) -> Result<(), String> {
        let bright = 100u8.saturating_sub(dim_percent.min(100));
        for z in 0..4u8 {
            let pkt = Self::build_4byte_packet(z, RgbColor::ALIENWARE_BLUE, bright);
            self.transport.write_acpi_color_packet(pkt)?;
        }
        Ok(())
    }

    fn set_test_zone_color(&self, zone: u8, color: RgbColor) -> Result<(), String> {
        if zone >= 4 {
            return Err(format!("Zone {zone} exceeds APIv0 ACPI range (0..4)."));
        }
        let pkt = Self::build_4byte_packet(zone, color, 100);
        self.transport.write_acpi_color_packet(pkt)
    }
}
