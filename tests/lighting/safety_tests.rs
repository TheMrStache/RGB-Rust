use alienrgb_rust::fan::{
    FanControlCapability, MAX_CONSECUTIVE_WMI_FAILURES, SensorFailureTracker,
    classify_fan_capabilities,
};
use alienrgb_rust::lighting::apiv0_acpi::ApiV0AcpiController;
use alienrgb_rust::lighting::apiv2::ApiV2Controller;
use alienrgb_rust::lighting::apiv3::ApiV3Controller;
use alienrgb_rust::lighting::apiv4::{AwElcController, PLATFORM_AURORA_R14_A};
use alienrgb_rust::lighting::apiv5::ApiV5Controller;
use alienrgb_rust::lighting::sim::{MockAcpiTransport, MockHidTransport};
use alienrgb_rust::lighting::{
    LightingBackend, LightingConfig, LightingMode, RgbColor, UnsupportedController, VID_ALIENWARE,
    VID_DARFON, VerificationStatus,
};
use std::sync::Arc;

fn r12_reply(subcmd: u8, b4: u8, b5: u8, b6: u8) -> Vec<u8> {
    let mut r = vec![0u8; 34];
    r[0] = 0x03;
    r[1] = 0x03;
    r[2] = 0x20;
    r[3] = subcmd;
    r[4] = b4;
    r[5] = b5;
    r[6] = b6;
    r
}

#[test]
fn apiv4_source_contains_zero_feature_report_calls() {
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/src/lighting/apiv4.rs");
    let src = std::fs::read_to_string(path).expect("read src/lighting/apiv4.rs");
    assert!(
        !src.contains("send_feature_report"),
        "apiv4.rs must contain ZERO send_feature_report calls"
    );
    assert!(
        !src.contains("write_feature_report"),
        "apiv4.rs must contain ZERO write_feature_report calls"
    );
}

#[test]
fn apiv4_rejects_out_of_range_zone_on_2zone_hardware() {
    let transport = Arc::new(MockHidTransport::with_replies(vec![
        r12_reply(0x02, 0x08, 0x0C, 2),
        r12_reply(0x00, 1, 1, 12),
    ]));
    let ctrl = AwElcController::from_transport(transport.clone(), false);

    assert!(ctrl.set_test_zone_color(2, RgbColor::TEST_GREEN).is_err());
    assert!(ctrl.set_test_zone_color(3, RgbColor::TEST_GREEN).is_err());
}

#[test]
fn fault_injection_err31_halts_cleanly_without_panic() {
    let transport = Arc::new(MockHidTransport::with_replies(vec![
        r12_reply(0x02, 0x08, 0x0C, 4),
        r12_reply(0x00, 1, 1, 12),
    ]));
    let ctrl = AwElcController::from_transport(transport.clone(), false);

    transport.inject_output_failure("HID output report failed: USB error (err=31)");
    let cfg = LightingConfig {
        mode: LightingMode::Static,
        ..Default::default()
    };
    let err = ctrl.apply_hardware_config(&cfg).unwrap_err();
    assert!(err.contains("err=31"));
    assert!(ctrl.apply_dim_all_zones(50).is_err());
    assert!(ctrl.set_test_zone_color(0, RgbColor::TEST_GREEN).is_err());
}

#[test]
fn unsupported_and_experimental_controllers_lock_nvm_and_power_slot() {
    let unsupported = UnsupportedController::new(Some((0x187C, 0xDEAD)), "Unknown PID");
    let cfg = LightingConfig::default();
    assert_eq!(
        unsupported.capabilities().verification_status,
        VerificationStatus::Unsupported
    );
    assert!(unsupported.apply_hardware_config(&cfg).is_err());
    assert!(unsupported.begin_stream_mode(&cfg).is_err());
    assert!(unsupported.apply_stream_frame(&cfg, 0.0).is_err());
    assert!(unsupported.apply_dim_all_zones(50).is_err());
    assert!(
        unsupported
            .set_test_zone_color(0, RgbColor::TEST_GREEN)
            .is_err()
    );
    assert!(unsupported.save_to_hardware(&cfg).is_err());
    assert!(
        unsupported
            .reset_hardware_state(RgbColor::CYBER_MINT)
            .is_err()
    );
    assert!(
        unsupported
            .rebind_power_slot_to_zone0(RgbColor::CYBER_MINT)
            .is_err()
    );

    let r14 = AwElcController::from_transport_with_platform_hint(
        Arc::new(MockHidTransport::with_replies(vec![
            vec![0u8; 34],
            r12_reply(0x02, 0x0A, 0x58, 4),
            vec![0u8; 34],
            r12_reply(0x00, 1, 0, 5),
        ])),
        false,
        Some(PLATFORM_AURORA_R14_A),
    );
    let backends: Vec<Box<dyn LightingBackend>> = vec![
        Box::new(r14),
        Box::new(ApiV5Controller::from_transport(
            Arc::new(MockHidTransport::with_replies(vec![])),
            VID_DARFON,
            0x0001,
        )),
        Box::new(ApiV3Controller::from_transport(
            Arc::new(MockHidTransport::with_replies(vec![])),
            VID_ALIENWARE,
            0x0530,
        )),
        Box::new(ApiV2Controller::from_transport(
            Arc::new(MockHidTransport::with_replies(vec![])),
            VID_ALIENWARE,
            0x0515,
        )),
        Box::new(ApiV0AcpiController::from_transport(
            Arc::new(MockAcpiTransport::new()),
            "Legacy R7",
        )),
    ];

    for b in backends {
        let caps = b.capabilities();
        assert_eq!(caps.verification_status, VerificationStatus::Experimental);
        assert!(!caps.supports_nvm_save);
        assert!(!caps.supports_power_slot_fix);
        assert!(b.save_to_hardware(&cfg).is_err());
        assert!(b.reset_hardware_state(RgbColor::ALIENWARE_BLUE).is_err());
        assert!(
            b.rebind_power_slot_to_zone0(RgbColor::ALIENWARE_BLUE)
                .is_err()
        );
    }
}

#[test]
fn fan_auto_only_capabilities_reject_manual_boost() {
    let caps = classify_fan_capabilities("WMI2", 2, &[1], false);
    assert_eq!(caps.control_mode, FanControlCapability::AutoOnly);
    assert!(!caps.supports_manual_boost);
    assert!(!caps.supports_per_channel_test);
}

#[test]
fn repeated_sensor_failure_triggers_bios_auto_reset() {
    let mut tracker = SensorFailureTracker::new(MAX_CONSECUTIVE_WMI_FAILURES);
    for _ in 0..(MAX_CONSECUTIVE_WMI_FAILURES - 1) {
        assert!(!tracker.record_failure());
    }
    assert!(tracker.record_failure());
    tracker.record_success();
    assert_eq!(tracker.consecutive_failures, 0);
}
