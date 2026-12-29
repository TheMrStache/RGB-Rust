use alienrgb_rust::lighting::VerificationStatus;
use alienrgb_rust::lighting::apiv4::{AwElcController, PLATFORM_AURORA_R12, PLATFORM_AURORA_R14_A};
use alienrgb_rust::lighting::sim::MockHidTransport;
use alienrgb_rust::lighting::{LightingBackend, LightingConfig, RgbColor};
use std::sync::Arc;

fn valid_reply(subcmd: u8, b4: u8, b5: u8, b6: u8) -> Vec<u8> {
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
fn r14_cleanup_guard_is_strictly_isolated_from_r12() {
    // 1. Aurora R12 (0x080C): cleanup guard MUST remain false
    let r12_transport = Arc::new(MockHidTransport::with_replies(vec![
        valid_reply(0x02, 0x08, 0x0C, 4),
        valid_reply(0x00, 1, 1, 12),
    ]));
    let r12 = AwElcController::from_transport_with_platform_hint(
        r12_transport.clone(),
        false,
        Some(PLATFORM_AURORA_R12),
    );
    assert!(!r12.r14_cleanup_ran());
    assert_eq!(
        r12.capabilities().verification_status,
        VerificationStatus::Verified
    );

    // 2. Aurora R14 (0x0A58) with stale/malformed packet ahead of 0x20 replies:
    let stale_noise = vec![0xFFu8; 34];
    let r14_transport = Arc::new(MockHidTransport::with_replies(vec![
        vec![0u8; 34], // pre-query flush
        stale_noise,   // filtered out by cleanup_r14_input_reply
        valid_reply(0x02, 0x0A, 0x58, 4),
        vec![0u8; 34], // post-elc flush
        valid_reply(0x00, 1, 0, 5),
    ]));
    let r14 = AwElcController::from_transport_with_platform_hint(
        r14_transport.clone(),
        false,
        Some(PLATFORM_AURORA_R14_A),
    );
    assert!(r14.r14_cleanup_ran());
    assert_eq!(r14.elc_config().map(|e| e.platform_id), Some(0x0A58));
    // Non-R12 platforms stay EXPERIMENTAL with NVM/power-slot locked.
    assert_eq!(
        r14.capabilities().verification_status,
        VerificationStatus::Experimental
    );
    assert!(!r14.capabilities().supports_nvm_save);
    assert!(r14.save_to_hardware(&LightingConfig::default()).is_err());
    assert!(
        r14.rebind_power_slot_to_zone0(RgbColor::CYBER_MINT)
            .is_err()
    );
}
