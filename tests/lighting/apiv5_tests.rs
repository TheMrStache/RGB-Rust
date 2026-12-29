use alienrgb_rust::lighting::apiv5::ApiV5Controller;
use alienrgb_rust::lighting::sim::MockHidTransport;
use alienrgb_rust::lighting::{
    ApiVersion, LightingBackend, LightingConfig, LightingMode, RgbColor, VID_DARFON,
    VerificationStatus,
};
use std::sync::Arc;

#[test]
fn apiv5_uses_64_byte_feature_reports_and_stays_experimental() {
    let t = Arc::new(MockHidTransport::with_replies(vec![]));
    let ctrl = ApiV5Controller::from_transport(t.clone(), VID_DARFON, 0x0001);
    let caps = ctrl.capabilities();
    assert_eq!(caps.api_version, ApiVersion::ApiV5);
    assert_eq!(caps.verification_status, VerificationStatus::Experimental);
    assert!(!caps.supports_nvm_save);
    assert!(ctrl.save_to_hardware(&LightingConfig::default()).is_err());

    let mut cfg = LightingConfig {
        mode: LightingMode::Static,
        ..Default::default()
    };
    cfg.colors.fill(RgbColor::CYBER_MINT);
    ctrl.apply_hardware_config(&cfg).unwrap();
    ctrl.apply_dim_all_zones(80).unwrap();

    let features = t.feature_writes.lock().unwrap();
    // apply_hardware_config (direct + dim) + apply_dim_all_zones = 3 feature reports
    assert_eq!(features.len(), 3);
    assert!(features.iter().all(|f| f.len() == 65));
    assert!(t.output_writes.lock().unwrap().is_empty());
}
