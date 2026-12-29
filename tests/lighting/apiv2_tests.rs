use alienrgb_rust::lighting::apiv2::{APIV2_REPORT_LEN, ApiV2Controller};
use alienrgb_rust::lighting::sim::MockHidTransport;
use alienrgb_rust::lighting::{
    ApiVersion, LightingBackend, LightingConfig, LightingMode, RgbColor, VID_ALIENWARE,
    VerificationStatus,
};
use std::sync::Arc;

#[test]
fn apiv2_downscales_8bit_to_4bit_in_9_byte_reports() {
    let (rg, b_hi) = ApiV2Controller::downscale_rgb_4bit(RgbColor {
        r: 0xF4,
        g: 0xA9,
        b: 0x3C,
    });
    assert_eq!(rg, 0xFA);
    assert_eq!(b_hi, 0x30);

    let t = Arc::new(MockHidTransport::with_replies(vec![]));
    let ctrl = ApiV2Controller::from_transport(t.clone(), VID_ALIENWARE, 0x0515);
    let caps = ctrl.capabilities();
    assert_eq!(caps.api_version, ApiVersion::ApiV2);
    assert_eq!(caps.verification_status, VerificationStatus::Experimental);
    assert!(!caps.supports_nvm_save);

    let mut cfg = LightingConfig {
        mode: LightingMode::Static,
        ..Default::default()
    };
    cfg.colors.fill(RgbColor::ALIENWARE_BLUE);
    ctrl.apply_hardware_config(&cfg).unwrap();

    let writes = t.output_writes.lock().unwrap();
    assert_eq!(writes.len(), 6);
    assert!(writes.iter().all(|w| w.len() == APIV2_REPORT_LEN));
    assert!(ctrl.set_test_zone_color(4, RgbColor::TEST_GREEN).is_err());
}
