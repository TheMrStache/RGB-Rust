use alienrgb_rust::lighting::apiv4::{AwElcController, STREAM_FRAME_CADENCE};
use alienrgb_rust::lighting::sim::MockHidTransport;
use alienrgb_rust::lighting::{
    ElcConfig, GradientStyle, LightingBackend, LightingConfig, LightingMode, RgbColor,
    VerificationStatus,
};
use std::sync::Arc;
use std::time::Duration;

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

fn spawn_r12_mock(zone_count: u8) -> (AwElcController, Arc<MockHidTransport>) {
    let replies = vec![
        r12_reply(0x02, 0x08, 0x0C, zone_count), // Platform 0x080C, zone_count
        r12_reply(0x00, 1, 1, 12),               // FW v1.1.12
    ];
    let transport = Arc::new(MockHidTransport::with_replies(replies));
    let ctrl = AwElcController::from_transport(transport.clone(), false);
    (ctrl, transport)
}

#[test]
fn r12_queries_elc_config_and_enforces_output_only_2_and_4_zones() {
    let (ctrl2, t2) = spawn_r12_mock(2);
    assert_eq!(
        ctrl2.elc_config(),
        Some(ElcConfig {
            platform_id: 0x080C,
            zone_count: 2
        })
    );
    assert_eq!(ctrl2.firmware_version(), Some((1, 1, 12)));
    assert_eq!(
        ctrl2.capabilities().verification_status,
        VerificationStatus::Verified
    );
    assert_eq!(ctrl2.stream_packet_delay(), Duration::from_millis(25));
    assert!(t2.feature_writes.lock().unwrap().is_empty());

    let (ctrl4, t4) = spawn_r12_mock(4);
    assert_eq!(ctrl4.detected_zone_count(), Some(4));
    assert_eq!(ctrl4.stream_packet_delay(), Duration::from_millis(25));

    let mut cfg = LightingConfig {
        mode: LightingMode::Static,
        ..Default::default()
    };
    cfg.colors.fill(RgbColor::ALIENWARE_BLUE);
    ctrl4.apply_hardware_config(&cfg).unwrap();

    let writes = t4.output_writes.lock().unwrap();
    // 2 init queries + Static batch (0x21 04, 0x21 01, 0x27 x4, 0x26 dim)
    let set_one_zones: Vec<u8> = writes
        .iter()
        .filter(|w| w[2] == 0x27)
        .map(|w| w[8])
        .collect();
    assert_eq!(set_one_zones, vec![0, 1, 2, 3]);
    assert!(
        !writes.iter().skip(2).any(|w| w[2] == 0x21 && w[4] == 0x03),
        "0x27 path must never close with 0x21 00 03 FF FF"
    );
    assert!(t4.feature_writes.lock().unwrap().is_empty());
}

#[test]
fn r12_all_modes_gradient_scanner_and_power_slot_isolation() {
    let (ctrl, t) = spawn_r12_mock(4);
    let mut cfg = LightingConfig {
        mode: LightingMode::Pulse,
        ..Default::default()
    };
    cfg.colors[0] = RgbColor::CYBER_PINK;
    cfg.colors[1] = RgbColor::CYBER_MINT;
    assert!(ctrl.should_use_0x27_stream(&cfg));
    ctrl.begin_stream_mode(&cfg).unwrap();
    ctrl.apply_stream_frame(&cfg, 0.25).unwrap();

    // Multi-pair 0x23/0x24 guard on 4-zone FW v1.1.12: distinct per-zone Pulse routes cleanly
    // through 0x27 instead of emitting multiple 0x23/0x24 pairs into volatile 0xFFFF.
    cfg.link_zones = true;
    assert!(!ctrl.should_use_0x27_stream(&cfg));
    let before = t.output_writes.lock().unwrap().len();
    ctrl.apply_hardware_config(&cfg).unwrap();
    let batch: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before..].to_vec();
    let select_cmds: Vec<&Vec<u8>> = batch.iter().filter(|w| w[2] == 0x23).collect();
    assert_eq!(select_cmds.len(), 0);
    assert!(batch.iter().any(|w| w[2] == 0x27));

    // When all 4 zones share identical color/actions, all 4 coalesce into 1 SelectZones(4) block.
    cfg.colors.fill(RgbColor::CYBER_MINT);
    let before_all = t.output_writes.lock().unwrap().len();
    ctrl.apply_hardware_config(&cfg).unwrap();
    let batch_all: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_all..].to_vec();
    let select_all: Vec<&Vec<u8>> = batch_all.iter().filter(|w| w[2] == 0x23).collect();
    assert_eq!(select_all.len(), 1);
    assert_eq!(select_all[0][5], 4);

    // Smooth dirty-zone 67ms min cadence (10 FPS on 4 zones / 15 FPS on 2 zones) + zero redundant writes
    assert_eq!(STREAM_FRAME_CADENCE, Duration::from_millis(67));
    cfg.mode = LightingMode::Gradient;
    cfg.gradient.style = GradientStyle::Flowing;
    cfg.link_zones = false;
    assert!(ctrl.should_use_0x27_stream(&cfg));
    ctrl.begin_stream_mode(&cfg).unwrap();
    ctrl.apply_stream_frame(&cfg, 0.0).unwrap();
    let after_first = t.output_writes.lock().unwrap().len();
    ctrl.apply_stream_frame(&cfg, 0.0).unwrap();
    assert_eq!(
        t.output_writes.lock().unwrap().len(),
        after_first,
        "Unchanged dirty-zone stream frame must emit 0 USB writes"
    );

    // Hardware-Only Sync Mode coalesces Flowing Gradient into 1 single SelectZones(4) pair with 15ms (0x000F) tempo
    cfg.hardware_only_sync = true;
    assert!(!ctrl.should_use_0x27_stream(&cfg));
    let before_hw_sync = t.output_writes.lock().unwrap().len();
    ctrl.apply_hardware_config(&cfg).unwrap();
    let hw_sync_pkts: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_hw_sync..].to_vec();
    let hw_sync_selects: Vec<&Vec<u8>> = hw_sync_pkts.iter().filter(|w| w[2] == 0x23).collect();
    assert_eq!(hw_sync_selects.len(), 1);
    assert_eq!(hw_sync_selects[0][5], 4);
    let hw_sync_actions: Vec<&Vec<u8>> = hw_sync_pkts.iter().filter(|w| w[2] == 0x24).collect();
    assert!(!hw_sync_actions.is_empty());
    // First action tempo bytes [6..8] must be 0x00 0x0F (15ms smooth MCU interpolation)
    assert_eq!(&hw_sync_actions[0][6..8], &[0x00, 0x0F]);
    cfg.hardware_only_sync = false;

    // Wave / Off / Brightness / Scanner
    cfg.mode = LightingMode::Wave;
    assert!(ctrl.uses_stream_engine(&cfg));
    ctrl.apply_stream_frame(&cfg, 0.5).unwrap();

    cfg.mode = LightingMode::Gradient;
    cfg.gradient.style = GradientStyle::Spatial;
    let before_spatial = t.output_writes.lock().unwrap().len();
    ctrl.apply_hardware_config(&cfg).unwrap();
    let spatial_pkts: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_spatial..].to_vec();
    assert!(spatial_pkts.iter().any(|w| w[2] == 0x27));
    assert!(!spatial_pkts.iter().any(|w| w[2] == 0x23));

    cfg.mode = LightingMode::Off;
    ctrl.apply_hardware_config(&cfg).unwrap();
    ctrl.apply_dim_all_zones(50).unwrap();
    ctrl.set_test_zone_color(1, RgbColor::TEST_GREEN).unwrap();

    // 0x22 PowerAnim must NEVER be emitted during normal volatile RGB operations
    assert!(
        !t.output_writes.lock().unwrap().iter().any(|w| w[2] == 0x22),
        "Normal RGB operations must not touch 0x22 PowerAnim"
    );

    let before_rebind = t.output_writes.lock().unwrap().len();
    ctrl.rebind_power_slot_to_zone0(RgbColor::ALIENWARE_BLUE)
        .unwrap();
    let rebind_pkts: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_rebind..].to_vec();
    assert!(rebind_pkts.iter().any(|w| w[2] == 0x22));

    // save_to_hardware auto-rebinds 0x005C and coalesces identical zones in 0x0061
    let uniform_cfg = LightingConfig {
        mode: LightingMode::Static,
        colors: [RgbColor::CYBER_MINT; 8],
        ..LightingConfig::default()
    };
    let before_save = t.output_writes.lock().unwrap().len();
    ctrl.save_to_hardware(&uniform_cfg).unwrap();
    let save_pkts: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_save..].to_vec();
    assert!(save_pkts.iter().any(|w| w[2] == 0x22 && w[4] == 0x02));
    assert!(
        save_pkts
            .iter()
            .any(|w| w[2] == 0x21 && w[4] == 0x02 && w[6] == 0x61)
    );
    assert!(
        save_pkts
            .iter()
            .any(|w| w[2] == 0x21 && w[4] == 0x06 && w[6] == 0x61)
    );

    // reset_hardware_state writes a valid single-pair Alienware Blue default in 0x0061 + 0x005C
    let before_reset = t.output_writes.lock().unwrap().len();
    ctrl.reset_hardware_state(RgbColor::ALIENWARE_BLUE).unwrap();
    let reset_pkts: Vec<Vec<u8>> = t.output_writes.lock().unwrap()[before_reset..].to_vec();
    assert!(reset_pkts.iter().any(|w| w[2] == 0x22 && w[4] == 0x02));
    assert!(
        reset_pkts
            .iter()
            .any(|w| w[2] == 0x23 && w[3] == 0x01 && w[5] == 4)
    );
    assert!(
        reset_pkts
            .iter()
            .any(|w| w[2] == 0x21 && w[4] == 0x02 && w[6] == 0x61)
    );
    assert!(
        reset_pkts
            .iter()
            .any(|w| w[2] == 0x21 && w[4] == 0x06 && w[6] == 0x61)
    );
    assert!(t.feature_writes.lock().unwrap().is_empty());
}
