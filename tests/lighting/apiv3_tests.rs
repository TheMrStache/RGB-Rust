use alienrgb_rust::lighting::apiv3::{APIV3_REPORT_LEN, ApiV3Controller};
use alienrgb_rust::lighting::sim::MockHidTransport;
use alienrgb_rust::lighting::{
    ApiVersion, LightingBackend, LightingConfig, LightingMode, RgbColor, VID_ALIENWARE,
    VerificationStatus,
};
use std::sync::Arc;

#[test]
fn apiv3_builds_12_byte_hid_reports_and_stays_experimental() {
    let t = Arc::new(MockHidTransport::with_replies(vec![]));
    let ctrl = ApiV3Controller::from_transport(t.clone(), VID_ALIENWARE, 0x0530);
    let caps = ctrl.capabilities();
    assert_eq!(caps.api_version, ApiVersion::ApiV3);
    assert_eq!(caps.verification_status, VerificationStatus::Experimental);
    assert!(!caps.supports_nvm_save);
    assert!(ctrl.save_to_hardware(&LightingConfig::default()).is_err());

    let mut cfg = LightingConfig {
        mode: LightingMode::Static,
        ..Default::default()
    };
    cfg.colors.fill(RgbColor::CYBER_PINK);
    ctrl.apply_hardware_config(&cfg).unwrap();

    let writes = t.output_writes.lock().unwrap();
    // Reset + 4 zone writes + Execute = 6 reports of 12 bytes
    assert_eq!(writes.len(), 6);
    assert!(writes.iter().all(|w| w.len() == APIV3_REPORT_LEN));
    assert!(ctrl.set_test_zone_color(4, RgbColor::TEST_GREEN).is_err());
}
