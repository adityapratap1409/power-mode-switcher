use crate::power_management::{
    describe_ac_line_status, describe_battery_status, describe_power_mode,
    get_configured_power_mode, get_system_power_status,
};

mod app_ui;
#[allow(dead_code)]
mod epic_discovery;
#[allow(dead_code)]
mod game_application;
#[allow(dead_code)]
mod game_library;
#[allow(dead_code)]
mod game_manager;
#[allow(dead_code)]
mod game_picker;
#[cfg(windows)]
mod game_process_monitor;
#[allow(dead_code)]
mod launcher_detection;
#[allow(dead_code)]
mod power_application;
#[allow(dead_code)]
mod power_coordinator;
#[allow(dead_code)]
mod power_management;
#[allow(dead_code)]
mod process_detection;
#[allow(dead_code)]
mod steam_discovery;
#[cfg(windows)]
mod windows_power_backend;
#[allow(dead_code)]
mod xbox_discovery;

fn main() -> eframe::Result<()> {
    let game_picker_application = match game_application::load_and_discover_game_picker() {
        Ok(application) => application,
        Err(error) => {
            eprintln!("Failed to load and update game library: {error}");
            std::process::exit(1);
        }
    };

    match get_system_power_status() {
        Ok(status) => {
            println!("System power status");
            println!(
                "  AC power: {}",
                describe_ac_line_status(status.ACLineStatus)
            );
            println!(
                "  Battery: {}",
                describe_battery_status(status.ACLineStatus, status.BatteryFlag)
            );
            if status.BatteryLifePercent == u8::MAX {
                println!("  Charge: Unknown");
            } else {
                println!("  Charge: {}%", status.BatteryLifePercent);
            }
            match get_configured_power_mode(status.ACLineStatus) {
                Ok((power_source, guid)) => println!(
                    "  Configured {power_source} power mode: {}",
                    describe_power_mode(&guid)
                ),
                Err(error) => eprintln!("Failed to retrieve configured power mode: {error}"),
            }
        }
        Err(error) => eprintln!("Failed to retrieve system power status: {error}"),
    }

    app_ui::run(game_picker_application)
}
