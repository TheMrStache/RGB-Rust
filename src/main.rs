#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use alienrgb_rust::{fan, gui, lighting, presets};

use hidapi::HidApi;
use lighting::apiv4::AwElcController;
use lighting::{
    LightingConfig, LightingMode, MAX_ZONES, RgbColor, ZONE_MESH_RING, ZONE_POWER, ZONE_RING,
    ZONE_SIDE_LOGO, apply_config_once, is_scan_vendor, open_best_backend, warn_if_awcc_running,
};
use presets::{PresetsFile, default_presets_path};
use std::env;
use std::process;
use std::thread;
use std::time::Duration;

#[cfg(all(windows, not(debug_assertions)))]
fn attach_parent_console() {
    const ATTACH_PARENT_PROCESS: u32 = u32::MAX;
    unsafe extern "system" {
        fn AttachConsole(dw_process_id: u32) -> i32;
    }
    unsafe {
        let _ = AttachConsole(ATTACH_PARENT_PROCESS);
    }
}

#[cfg(not(all(windows, not(debug_assertions))))]
fn attach_parent_console() {}

fn scan_devices() -> Result<(), String> {
    let api = HidApi::new().map_err(|e| format!("Failed to initialize HID API: {e}"))?;
    let mut total = 0usize;
    let mut matched = 0usize;

    for dev in api.device_list() {
        total += 1;
        let vid = dev.vendor_id();
        if !is_scan_vendor(vid) {
            continue;
        }
        matched += 1;
        println!(
            "[{matched}] VID: 0x{vid:04X} | PID: 0x{:04X} | Manufacturer: {} | Product: {} | Usage Page: 0x{:04X} | Usage: 0x{:04X} | Interface: {}",
            dev.product_id(),
            dev.manufacturer_string().unwrap_or("<none>"),
            dev.product_string().unwrap_or("<none>"),
            dev.usage_page(),
            dev.usage(),
            dev.interface_number(),
        );
    }

    if matched == 0 {
        println!(
            "No HID devices found for VID 0x187C or 0x0D62 (scanned {total} HID devices total)."
        );
    } else {
        println!("Found {matched} matching HID device(s) (out of {total} total).");
    }

    Ok(())
}

fn parse_zone_arg(zone_arg: &str) -> Result<u8, String> {
    zone_arg
        .parse()
        .map_err(|_| format!("Invalid zone ID '{zone_arg}': expected an integer between 0 and 255"))
}

fn parse_zone_color_pair(spec: &str) -> Result<(u8, RgbColor), String> {
    let (zone_str, hex_str) = spec
        .split_once('=')
        .ok_or_else(|| format!("Invalid zone=color pair '{spec}': expected <id>=<hex>"))?;
    Ok((parse_zone_arg(zone_str)?, RgbColor::from_hex(hex_str)?))
}

fn test_zone(zone_arg: &str, hex_arg: &str) -> Result<(), String> {
    let zone = parse_zone_arg(zone_arg)?;
    let color = RgbColor::from_hex(hex_arg)?;

    warn_if_awcc_running();
    let api = HidApi::new().map_err(|e| format!("Failed to initialize HID API: {e}"))?;
    let backend = open_best_backend(&api)?;
    backend.set_test_zone_color(zone, color)?;

    println!("Sent volatile color {} to zone {zone}.", color.to_hex());
    Ok(())
}

fn test_batch(specs: &[String]) -> Result<(), String> {
    let pairs: Vec<(u8, RgbColor)> = specs
        .iter()
        .map(|s| parse_zone_color_pair(s))
        .collect::<Result<_, _>>()?;

    warn_if_awcc_running();
    let api = HidApi::new().map_err(|e| format!("Failed to initialize HID API: {e}"))?;
    let controller = AwElcController::open(&api)?;
    controller.set_zones_direct_color(&pairs, 0, Duration::from_millis(50))?;

    let summary: Vec<String> = pairs
        .iter()
        .map(|(z, c)| format!("zone {z} -> {}", c.to_hex()))
        .collect();
    println!("Sent volatile batch: {}", summary.join(", "));
    Ok(())
}

fn apply_and_save_config(cfg: &LightingConfig, mut pf: PresetsFile) -> Result<(), String> {
    warn_if_awcc_running();
    apply_config_once(cfg)?;
    pf.set_state(cfg);
    let path = default_presets_path();
    pf.save(&path)?;
    println!(
        "Applied mode={:?} | Power: {} | Small Ring: {} | Mesh Ring: {} | Side Logo: {}",
        cfg.mode,
        cfg.colors[0].to_hex(),
        cfg.colors[1].to_hex(),
        cfg.colors[2].to_hex(),
        cfg.colors[3].to_hex(),
    );
    Ok(())
}

fn cmd_set(target: &str, hex_arg: &str) -> Result<(), String> {
    let color = RgbColor::from_hex(hex_arg)?;
    let pf = PresetsFile::load_or_create(&default_presets_path())?;
    let mut cfg = pf.current_config();
    cfg.mode = LightingMode::Static;

    match target {
        "power" => {
            cfg.colors[ZONE_POWER as usize] = color;
            cfg.enabled[ZONE_POWER as usize] = true;
        }
        "ring" => {
            cfg.colors[ZONE_RING as usize] = color;
            cfg.enabled[ZONE_RING as usize] = true;
        }
        "mesh" | "chassis" | "zone2" => {
            cfg.colors[ZONE_MESH_RING as usize] = color;
            cfg.enabled[ZONE_MESH_RING as usize] = true;
        }
        "sides" | "logo" | "zone3" => {
            cfg.colors[ZONE_SIDE_LOGO as usize] = color;
            cfg.enabled[ZONE_SIDE_LOGO as usize] = true;
        }
        "all" => cfg.colors = [color; MAX_ZONES],
        _ => {
            return Err(format!(
                "Unknown target '{target}': expected 'ring', 'power', 'mesh', 'sides', or 'all'"
            ));
        }
    }

    apply_and_save_config(&cfg, pf)
}

fn cmd_off() -> Result<(), String> {
    let pf = PresetsFile::load_or_create(&default_presets_path())?;
    let mut cfg = pf.current_config();
    cfg.mode = LightingMode::Off;
    apply_and_save_config(&cfg, pf)
}

fn cmd_preset(name: &str) -> Result<(), String> {
    let pf = PresetsFile::load_or_create(&default_presets_path())?;
    let cfg = pf.get_preset_preserving_hardware(name)?;
    apply_and_save_config(&cfg, pf)
}

fn cmd_fix_power_slot() -> Result<(), String> {
    warn_if_awcc_running();
    let pf = PresetsFile::load_or_create(&default_presets_path())?;
    let cfg = pf.current_config();
    let api = HidApi::new().map_err(|e| format!("Failed to initialize HID API: {e}"))?;
    let backend = open_best_backend(&api)?;
    backend.rebind_power_slot_to_zone0(cfg.colors[ZONE_POWER as usize])?;
    if backend.uses_stream_engine(&cfg) {
        backend.begin_stream_mode(&cfg)?;
        backend.apply_stream_frame(&cfg, 0.0)?;
    } else {
        backend.apply_hardware_config(&cfg)?;
    }
    println!("Reset power slot 0x005C to Zone 0 (non-looping, 1 ms) and re-applied active zones.");
    Ok(())
}

fn cmd_startup() -> Result<(), String> {
    let pf = PresetsFile::load_or_create(&default_presets_path())?;
    let cfg = pf.current_config();
    for attempt in 0..4 {
        match apply_config_once(&cfg) {
            Ok(()) => return Ok(()),
            Err(_) if attempt < 3 => thread::sleep(Duration::from_millis(800)),
            Err(err) => return Err(err),
        }
    }
    Ok(())
}

fn print_usage() {
    println!(
        "AlienRGB Rust — Multi-Model Alienware Controller (v{})",
        env!("CARGO_PKG_VERSION")
    );
    println!();
    println!("Usage:");
    println!("  alienrgb-rust                      Launch Studio GUI (minimizes to tray on close)");
    println!("  alienrgb-rust gui                  Launch Studio GUI");
    println!(
        "  alienrgb-rust --minimized          Launch minimized to system tray (RGB + Fan Control)"
    );
    println!("  alienrgb-rust set power <#RRGGBB>  Set Power Button (Zone 0)");
    println!("  alienrgb-rust set ring <#RRGGBB>   Set Front Small Ring (Zone 1)");
    println!("  alienrgb-rust set mesh <#RRGGBB>   Set Front Mesh Ring (Zone 2)");
    println!("  alienrgb-rust set sides <#RRGGBB>  Set Side ALIENWARE Logo (Zone 3)");
    println!("  alienrgb-rust set all <#RRGGBB>    Set all enabled zones to the same color");
    println!("  alienrgb-rust off                  Hardware dim all zones off");
    println!("  alienrgb-rust preset <name>        Apply a scene/preset from presets.toml");
    println!("  alienrgb-rust --fix-power-slot     Reset power slot 0x005C to non-looping Zone 0");
    println!("  alienrgb-rust --startup            Apply saved state silently (Windows startup)");
    println!("  alienrgb-rust --scan               Read-only HID scan");
    println!("  alienrgb-rust --fan-scan           Read-only WMI fan & sensor scan (Admin)");
    println!("  alienrgb-rust --test-zone <id> <hex>");
    println!("  alienrgb-rust --test-batch <id>=<hex> [...]");
    println!("  alienrgb-rust --version            Print application version");
}

#[cfg(windows)]
fn ensure_single_gui_instance() -> bool {
    const ERROR_ALREADY_EXISTS: u32 = 183;

    unsafe extern "system" {
        fn CreateMutexW(
            lp_mutex_attributes: *const core::ffi::c_void,
            b_initial_owner: i32,
            lp_name: *const u16,
        ) -> isize;
        fn GetLastError() -> u32;
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(isize, isize) -> i32,
            l_param: isize,
        ) -> i32;
        fn GetWindowTextW(hwnd: isize, lp_string: *mut u16, n_max_count: i32) -> i32;
    }

    unsafe extern "system" fn enum_cb(hwnd: isize, _lparam: isize) -> i32 {
        let mut buf = [0u16; 128];
        let len = unsafe { GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if len > 0 {
            let title = String::from_utf16_lossy(&buf[..len as usize]);
            if title.starts_with("AlienRGB Rust") {
                alienrgb_rust::tray::show_win32_window(hwnd);
                return 0;
            }
        }
        1
    }

    let name: Vec<u16> = "Local\\AlienRGBRustGuiSingleton\0".encode_utf16().collect();
    let handle = unsafe { CreateMutexW(core::ptr::null(), 0, name.as_ptr()) };
    if handle != 0 && unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        unsafe {
            let _ = EnumWindows(enum_cb, 0);
        }
        return false;
    }
    true
}

#[cfg(not(windows))]
fn ensure_single_gui_instance() -> bool {
    true
}

fn main() {
    let args: Vec<String> = env::args().collect();
    let is_silent_startup =
        matches!(args.get(1).map(String::as_str), Some("--startup")) && args.len() == 2;
    if args.len() > 1 && !is_silent_startup {
        attach_parent_console();
    }

    let res = match args.get(1).map(String::as_str) {
        None | Some("gui") if args.len() <= 2 => {
            if ensure_single_gui_instance() {
                gui::run_gui(false)
            } else {
                Ok(())
            }
        }
        Some("--minimized") if args.len() == 2 => {
            if ensure_single_gui_instance() {
                gui::run_gui(true)
            } else {
                Ok(())
            }
        }
        Some("--startup") if args.len() == 2 => cmd_startup(),
        Some("--fix-power-slot") if args.len() == 2 => cmd_fix_power_slot(),
        Some("set") if args.len() == 4 => cmd_set(&args[2], &args[3]),
        Some("off") if args.len() == 2 => cmd_off(),
        Some("preset") if args.len() == 3 => cmd_preset(&args[2]),
        Some("--scan") if args.len() == 2 => scan_devices(),
        Some("--fan-scan") if args.len() == 2 => fan::scan_wmi_fans_cli().map(|s| println!("{s}")),
        Some("--test-zone") if args.len() == 4 => test_zone(&args[2], &args[3]),
        Some("--test-batch") if args.len() >= 3 => test_batch(&args[2..]),
        Some("--version" | "-V") => {
            println!("alienrgb-rust {}", env!("CARGO_PKG_VERSION"));
            return;
        }
        Some("--help" | "-h") => {
            print_usage();
            return;
        }
        _ => {
            print_usage();
            process::exit(2);
        }
    };

    if let Err(err) = res {
        if !is_silent_startup {
            eprintln!("Error: {err}");
        }
        process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_batch_pair() {
        assert_eq!(
            parse_zone_color_pair("0=#FF0000"),
            Ok((
                0,
                RgbColor {
                    r: 0xFF,
                    g: 0x00,
                    b: 0x00
                }
            ))
        );
        assert!(parse_zone_color_pair("0:#FF0000").is_err());
    }
}
