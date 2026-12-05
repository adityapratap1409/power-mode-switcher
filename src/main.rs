use std::io;
use windows_sys::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};

fn get_system_power_status() -> io::Result<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();

    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(status)
}

fn describe_ac_line_status(status: u8) -> &'static str {
    match status {
        0 => "Offline",
        1 => "Online",
        _ => "Unknown",
    }
}

fn describe_battery_status(ac_line_status: u8, flag: u8) -> String {
    if flag == u8::MAX {
        return "Unknown".to_owned();
    }
    if flag & 128 != 0 {
        return "No battery".to_owned();
    }

    let mut levels = Vec::new();
    if flag == 0 {
        levels.push("Normal 33%-66%");
    } else if flag & 1 != 0 {
        levels.push("High");
    }
    if flag & 2 != 0 {
        levels.push("Low");
    }
    if flag & 4 != 0 {
        levels.push("Critical");
    }

    let unknown_flags = flag & !(1 | 2 | 4 | 8);
    if levels.is_empty() && flag & 8 == 0 && flag != 0 {
        return format!("Other (0x{flag:02X})");
    }

    let operation = if flag & 8 != 0 {
        Some("Charging")
    } else {
        match ac_line_status {
            0 => Some("Discharging"),
            1 => None,
            _ => Some("Unknown"),
        }
    };

    let mut description = match (operation, levels.is_empty()) {
        (Some(operation), false) => format!("{operation} ({})", levels.join(", ")),
        (Some(operation), true) => operation.to_owned(),
        (None, false) => levels.join(", "),
        (None, true) => "Unknown".to_owned(),
    };

    if unknown_flags != 0 {
        description.push_str(&format!(" (other flags: 0x{unknown_flags:02X})"));
    }

    description
}

fn main() {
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
        }
        Err(error) => {
            eprintln!("Failed to retrieve system power status: {error}");
            std::process::exit(1);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{describe_ac_line_status, describe_battery_status};

    #[test]
    fn describes_ac_line_status_values() {
        assert_eq!(describe_ac_line_status(0), "Offline");
        assert_eq!(describe_ac_line_status(1), "Online");
        assert_eq!(describe_ac_line_status(255), "Unknown");
    }

    #[test]
    fn describes_battery_status_using_flags_and_ac_line() {
        assert_eq!(describe_battery_status(1, 1), "High");
        assert_eq!(describe_battery_status(1, 0), "Normal 33%-66%");
        assert_eq!(
            describe_battery_status(0, 0),
            "Discharging (Normal 33%-66%)"
        );
        assert_eq!(describe_battery_status(255, 0), "Unknown (Normal 33%-66%)");
        assert_eq!(describe_battery_status(0, 2), "Discharging (Low)");
        assert_eq!(describe_battery_status(0, 4), "Discharging (Critical)");
        assert_eq!(describe_battery_status(1, 8), "Charging");
        assert_eq!(describe_battery_status(0, 10), "Charging (Low)");
        assert_eq!(describe_battery_status(255, 1), "Unknown (High)");
        assert_eq!(describe_battery_status(1, 128), "No battery");
        assert_eq!(describe_battery_status(1, 255), "Unknown");
        assert_eq!(describe_battery_status(1, 16), "Other (0x10)");
    }
}
