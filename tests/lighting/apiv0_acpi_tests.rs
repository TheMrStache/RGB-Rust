use alienrgb_rust::lighting::apiv0_acpi::ApiV0AcpiController;
use alienrgb_rust::lighting::sim::MockAcpiTransport;
use alienrgb_rust::lighting::{
    ApiVersion, LightingBackend, LightingConfig, LightingMode, RgbColor, VerificationStatus,
};
use std::sync::Arc;

#[test]
fn apiv0_acpi_emits_4_byte_packets_and_locks_nvm() {
    let transport = Arc::new(MockAcpiTransport::new());
    let ctrl = ApiV0AcpiController::from_transport(transport.clone(), "Aurora R7 Legacy ACPI");
    let caps = ctrl.capabilities();
    assert_eq!(caps.api_version, ApiVersion::ApiV0Acpi);
    assert_eq!(caps.verification_status, VerificationStatus::Experimental);
    assert!(!caps.supports_nvm_save);
    assert!(ctrl.save_to_hardware(&LightingConfig::default()).is_err());

    let mut cfg = LightingConfig {
        mode: LightingMode::Static,
        brightness: 80,
        ..Default::default()
    };
    cfg.colors.fill(RgbColor::CYBER_MINT);
    ctrl.apply_hardware_config(&cfg).unwrap();

    let pkts = transport.packets.lock().unwrap();
    assert_eq!(pkts.len(), 4);
    assert_eq!(pkts[0], [0, 0x0F, 0x81, 80]);
    assert!(ctrl.set_test_zone_color(4, RgbColor::TEST_GREEN).is_err());
}
