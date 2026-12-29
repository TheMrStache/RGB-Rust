use alienrgb_rust::lighting::{
    DetectedProtocol, DeviceEvidence, LightingBackend, UnsupportedController, VID_ALIENWARE,
    VID_DARFON, VerificationStatus, classify_multi_evidence,
};

#[test]
fn dispatcher_requires_multi_evidence_and_fails_safe_on_ambiguity() {
    let r12 = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_ALIENWARE),
        pid: Some(0x0550),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        output_len: Some(34),
        platform_id: Some(0x080C),
        firmware_version: Some((1, 1, 12)),
        ..Default::default()
    });
    assert_eq!(r12.protocol, DetectedProtocol::ApiV4);
    assert_eq!(r12.verification, VerificationStatus::Verified);

    let r14_unknown_fw = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_ALIENWARE),
        pid: Some(0x0550),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        output_len: Some(34),
        platform_id: Some(0x0A58),
        firmware_version: Some((2, 0, 1)),
        ..Default::default()
    });
    assert_eq!(r14_unknown_fw.protocol, DetectedProtocol::ApiV4);
    assert_eq!(
        r14_unknown_fw.verification,
        VerificationStatus::Experimental
    );

    let wrong_len = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_ALIENWARE),
        pid: Some(0x0550),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        output_len: Some(64),
        ..Default::default()
    });
    assert_eq!(wrong_len.protocol, DetectedProtocol::Unsupported);
    assert_eq!(wrong_len.verification, VerificationStatus::Unsupported);

    let wrong_vid = classify_multi_evidence(&DeviceEvidence {
        vid: Some(0x1234),
        pid: Some(0x0550),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        output_len: Some(34),
        ..Default::default()
    });
    assert_eq!(wrong_vid.protocol, DetectedProtocol::Unsupported);

    let v5 = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_DARFON),
        pid: Some(0x0001),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        feature_len: Some(64),
        ..Default::default()
    });
    assert_eq!(v5.protocol, DetectedProtocol::ApiV5);
    assert_eq!(v5.verification, VerificationStatus::Experimental);

    let v3 = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_ALIENWARE),
        pid: Some(0x0530),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        output_len: Some(12),
        ..Default::default()
    });
    assert_eq!(v3.protocol, DetectedProtocol::ApiV3);
    assert_eq!(v3.verification, VerificationStatus::Experimental);

    let v2 = classify_multi_evidence(&DeviceEvidence {
        vid: Some(VID_ALIENWARE),
        pid: Some(0x0515),
        usage_page: Some(0xFF00),
        usage: Some(0x0001),
        feature_len: Some(9),
        ..Default::default()
    });
    assert_eq!(v2.protocol, DetectedProtocol::ApiV2);
    assert_eq!(v2.verification, VerificationStatus::Experimental);

    let acpi = classify_multi_evidence(&DeviceEvidence {
        acpi_lighting_available: true,
        ..Default::default()
    });
    assert_eq!(acpi.protocol, DetectedProtocol::ApiV0Acpi);
    assert_eq!(acpi.verification, VerificationStatus::Experimental);

    let unknown = UnsupportedController::new(Some((0x187C, 0x9999)), "Ambiguous device");
    assert_eq!(
        unknown.capabilities().verification_status,
        VerificationStatus::Unsupported
    );
    assert!(unknown.apply_dim_all_zones(50).is_err());
}
