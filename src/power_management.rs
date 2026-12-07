use std::io;

use windows_sys::Win32::System::Power::{
    GetSystemPowerStatus, PowerSetActiveScheme, SYSTEM_POWER_STATUS,
};
use windows_sys::core::GUID;

const GUID_BEST_POWER_EFFICIENCY: GUID = GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a);
const GUID_BALANCED: GUID = GUID::from_u128(0x00000000_0000_0000_0000_000000000000);
const GUID_BEST_PERFORMANCE: GUID = GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238);
const GUID_BALANCED_POWER_PLAN: GUID = GUID::from_u128(0x381b4222_f694_41f0_9685_ff5bb260df2e);
const GUID_ULTIMATE_PERFORMANCE_POWER_PLAN: GUID =
    GUID::from_u128(0x2dadf720_4778_4831_b718_1ab73d089553);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PowerPlan {
    Balanced,
    UltimatePerformance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PowerMode {
    BestPowerEfficiency,
    Balanced,
    BestPerformance,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct PowerDecision {
    pub(crate) plan: PowerPlan,
    pub(crate) mode: Option<PowerMode>,
}

#[link(name = "PowrProf")]
unsafe extern "system" {
    fn PowerGetUserConfiguredACPowerMode(power_mode_guid: *mut GUID) -> u32;
    fn PowerGetUserConfiguredDCPowerMode(power_mode_guid: *mut GUID) -> u32;
    fn PowerSetUserConfiguredACPowerMode(power_mode_guid: *const GUID) -> u32;
    fn PowerSetUserConfiguredDCPowerMode(power_mode_guid: *const GUID) -> u32;
}

pub(crate) fn decide_power_actions(
    ac_line_status: u8,
    supported_game_running: bool,
) -> io::Result<PowerDecision> {
    match ac_line_status {
        0 => Ok(PowerDecision {
            plan: PowerPlan::Balanced,
            mode: Some(PowerMode::BestPowerEfficiency),
        }),
        1 if supported_game_running => Ok(PowerDecision {
            plan: PowerPlan::UltimatePerformance,
            mode: None,
        }),
        1 => Ok(PowerDecision {
            plan: PowerPlan::Balanced,
            mode: Some(PowerMode::Balanced),
        }),
        status => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Cannot decide power actions for AC line status {status}"),
        )),
    }
}

pub(crate) fn get_system_power_status() -> io::Result<SYSTEM_POWER_STATUS> {
    let mut status = SYSTEM_POWER_STATUS::default();

    if unsafe { GetSystemPowerStatus(&mut status) } == 0 {
        return Err(io::Error::last_os_error());
    }

    Ok(status)
}

pub(crate) fn get_configured_power_mode(ac_line_status: u8) -> io::Result<(&'static str, GUID)> {
    match ac_line_status {
        1 => Ok(("AC", get_ac_configured_power_mode()?)),
        0 => Ok(("DC", get_dc_configured_power_mode()?)),
        status => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("Cannot select a configured power mode for AC line status {status}"),
        )),
    }
}

fn get_configured_power_mode_with(
    function_name: &str,
    getter: unsafe extern "system" fn(*mut GUID) -> u32,
) -> io::Result<GUID> {
    let mut power_mode_guid = GUID::default();
    let error_code = unsafe { getter(&mut power_mode_guid) };
    if error_code != 0 {
        let os_error = io::Error::from_raw_os_error(error_code as i32);
        return Err(io::Error::new(
            os_error.kind(),
            format!("{function_name} failed: {os_error}"),
        ));
    }

    Ok(power_mode_guid)
}

pub(crate) fn get_ac_configured_power_mode() -> io::Result<GUID> {
    get_configured_power_mode_with(
        "PowerGetUserConfiguredACPowerMode",
        PowerGetUserConfiguredACPowerMode,
    )
}

pub(crate) fn get_dc_configured_power_mode() -> io::Result<GUID> {
    get_configured_power_mode_with(
        "PowerGetUserConfiguredDCPowerMode",
        PowerGetUserConfiguredDCPowerMode,
    )
}

pub(crate) fn power_mode_guid(mode: PowerMode) -> GUID {
    match mode {
        PowerMode::BestPowerEfficiency => GUID_BEST_POWER_EFFICIENCY,
        PowerMode::Balanced => GUID_BALANCED,
        PowerMode::BestPerformance => GUID_BEST_PERFORMANCE,
    }
}

pub(crate) fn power_plan_guid(plan: PowerPlan) -> GUID {
    match plan {
        PowerPlan::Balanced => GUID_BALANCED_POWER_PLAN,
        PowerPlan::UltimatePerformance => GUID_ULTIMATE_PERFORMANCE_POWER_PLAN,
    }
}

fn set_active_power_plan(plan: PowerPlan) -> io::Result<()> {
    let scheme_guid = power_plan_guid(plan);
    let error_code = unsafe { PowerSetActiveScheme(std::ptr::null_mut(), &scheme_guid) };

    if error_code != 0 {
        let os_error = io::Error::from_raw_os_error(error_code as i32);
        return Err(io::Error::new(
            os_error.kind(),
            format!("PowerSetActiveScheme failed with Win32 error code {error_code}: {os_error}"),
        ));
    }

    Ok(())
}

#[allow(dead_code)]
fn set_balanced_power_plan() -> io::Result<()> {
    set_active_power_plan(PowerPlan::Balanced)
}

#[allow(dead_code)]
fn set_ultimate_performance_power_plan() -> io::Result<()> {
    set_active_power_plan(PowerPlan::UltimatePerformance)
}

type PowerModeSetter = unsafe extern "system" fn(*const GUID) -> u32;

fn set_configured_power_mode_guid(
    power_mode_guid: &GUID,
    function_name: &str,
    setter: PowerModeSetter,
) -> io::Result<()> {
    let error_code = unsafe { setter(power_mode_guid) };

    if error_code != 0 {
        let os_error = io::Error::from_raw_os_error(error_code as i32);
        return Err(io::Error::new(
            os_error.kind(),
            format!("{function_name} failed with Win32 error code {error_code}: {os_error}"),
        ));
    }

    Ok(())
}

fn set_configured_power_mode(
    mode: PowerMode,
    function_name: &str,
    setter: PowerModeSetter,
) -> io::Result<()> {
    set_configured_power_mode_guid(&power_mode_guid(mode), function_name, setter)
}

pub(crate) fn set_ac_configured_power_mode_guid(power_mode_guid: &GUID) -> io::Result<()> {
    set_configured_power_mode_guid(
        power_mode_guid,
        "PowerSetUserConfiguredACPowerMode",
        PowerSetUserConfiguredACPowerMode,
    )
}

pub(crate) fn set_dc_configured_power_mode_guid(power_mode_guid: &GUID) -> io::Result<()> {
    set_configured_power_mode_guid(
        power_mode_guid,
        "PowerSetUserConfiguredDCPowerMode",
        PowerSetUserConfiguredDCPowerMode,
    )
}

#[allow(dead_code)]
fn set_ac_configured_power_mode(mode: PowerMode) -> io::Result<()> {
    set_configured_power_mode(
        mode,
        "PowerSetUserConfiguredACPowerMode",
        PowerSetUserConfiguredACPowerMode,
    )
}

#[allow(dead_code)]
fn set_dc_configured_power_mode(mode: PowerMode) -> io::Result<()> {
    set_configured_power_mode(
        mode,
        "PowerSetUserConfiguredDCPowerMode",
        PowerSetUserConfiguredDCPowerMode,
    )
}

pub(crate) fn guids_equal(left: &GUID, right: &GUID) -> bool {
    left.data1 == right.data1
        && left.data2 == right.data2
        && left.data3 == right.data3
        && left.data4 == right.data4
}

pub(crate) fn describe_power_mode(guid: &GUID) -> &'static str {
    known_power_mode_description(guid).unwrap_or("Unknown power mode")
}

pub(crate) fn describe_power_mode_guid(guid: &GUID) -> String {
    known_power_mode_description(guid)
        .map(str::to_owned)
        .unwrap_or_else(|| format!("Unknown ({})", format_guid(guid)))
}

pub(crate) fn describe_power_plan_guid(guid: &GUID) -> String {
    if guids_equal(guid, &GUID_BALANCED_POWER_PLAN) {
        "Balanced".to_owned()
    } else if guids_equal(guid, &GUID_ULTIMATE_PERFORMANCE_POWER_PLAN) {
        "Ultimate Performance".to_owned()
    } else {
        format!("Unknown ({})", format_guid(guid))
    }
}

fn known_power_mode_description(guid: &GUID) -> Option<&'static str> {
    if guids_equal(guid, &GUID_BEST_POWER_EFFICIENCY) {
        Some("Best power efficiency")
    } else if guids_equal(guid, &GUID_BALANCED) {
        Some("Balanced")
    } else if guids_equal(guid, &GUID_BEST_PERFORMANCE) {
        Some("Best performance")
    } else {
        None
    }
}

fn format_guid(guid: &GUID) -> String {
    format!(
        "{{{:08x}-{:04x}-{:04x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}}}",
        guid.data1,
        guid.data2,
        guid.data3,
        guid.data4[0],
        guid.data4[1],
        guid.data4[2],
        guid.data4[3],
        guid.data4[4],
        guid.data4[5],
        guid.data4[6],
        guid.data4[7],
    )
}

pub(crate) fn describe_ac_line_status(status: u8) -> &'static str {
    match status {
        0 => "Offline",
        1 => "Online",
        _ => "Unknown",
    }
}

pub(crate) fn describe_battery_status(ac_line_status: u8, flag: u8) -> String {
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

#[cfg(test)]
mod tests {
    use super::{
        GUID_BALANCED, GUID_BALANCED_POWER_PLAN, GUID_BEST_PERFORMANCE, GUID_BEST_POWER_EFFICIENCY,
        GUID_ULTIMATE_PERFORMANCE_POWER_PLAN, PowerDecision, PowerMode, PowerPlan,
        decide_power_actions, describe_ac_line_status, describe_battery_status,
        describe_power_mode, describe_power_mode_guid, describe_power_plan_guid, guids_equal,
        power_mode_guid, power_plan_guid,
    };
    use windows_sys::core::GUID;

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

    #[test]
    fn describes_configured_power_mode_guids() {
        assert_eq!(
            describe_power_mode(&GUID::from_u128(0x961cc777_2547_4f9d_8174_7d86181b8a7a)),
            "Best power efficiency"
        );
        assert_eq!(
            describe_power_mode(&GUID::from_u128(0x00000000_0000_0000_0000_000000000000)),
            "Balanced"
        );
        assert_eq!(
            describe_power_mode(&GUID::from_u128(0xded574b5_45a0_4f42_8737_46345c09c238)),
            "Best performance"
        );
        assert_eq!(
            describe_power_mode(&GUID::from_u128(0x12345678_1234_5678_1234_567812345678)),
            "Unknown power mode"
        );
    }

    #[test]
    fn describes_known_power_plan_guids_and_preserves_unknown_guid() {
        assert_eq!(
            describe_power_plan_guid(&GUID_BALANCED_POWER_PLAN),
            "Balanced"
        );
        assert_eq!(
            describe_power_plan_guid(&GUID_ULTIMATE_PERFORMANCE_POWER_PLAN),
            "Ultimate Performance"
        );
        assert_eq!(
            describe_power_plan_guid(&GUID::from_u128(0x12345678_1234_5678_1234_567812345678)),
            "Unknown ({12345678-1234-5678-1234-567812345678})"
        );
    }

    #[test]
    fn formats_known_power_modes_and_preserves_unknown_guid() {
        assert_eq!(
            describe_power_mode_guid(&GUID_BEST_POWER_EFFICIENCY),
            "Best power efficiency"
        );
        assert_eq!(describe_power_mode_guid(&GUID_BALANCED), "Balanced");
        assert_eq!(
            describe_power_mode_guid(&GUID_BEST_PERFORMANCE),
            "Best performance"
        );
        assert_eq!(
            describe_power_mode_guid(&GUID::from_u128(0x12345678_1234_5678_1234_567812345678)),
            "Unknown ({12345678-1234-5678-1234-567812345678})"
        );
    }

    #[test]
    fn maps_power_modes_to_guids() {
        assert!(guids_equal(
            &power_mode_guid(PowerMode::BestPowerEfficiency),
            &GUID_BEST_POWER_EFFICIENCY
        ));
        assert!(guids_equal(
            &power_mode_guid(PowerMode::Balanced),
            &GUID_BALANCED
        ));
        assert!(guids_equal(
            &power_mode_guid(PowerMode::BestPerformance),
            &GUID_BEST_PERFORMANCE
        ));
    }

    #[test]
    fn maps_power_plans_to_guids() {
        assert!(guids_equal(
            &power_plan_guid(PowerPlan::Balanced),
            &GUID_BALANCED_POWER_PLAN
        ));
        assert!(guids_equal(
            &power_plan_guid(PowerPlan::UltimatePerformance),
            &GUID_ULTIMATE_PERFORMANCE_POWER_PLAN
        ));
    }

    #[test]
    fn battery_without_game_uses_balanced_plan_and_efficiency_mode() {
        assert_eq!(
            decide_power_actions(0, false).unwrap(),
            PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::BestPowerEfficiency),
            }
        );
    }

    #[test]
    fn battery_with_game_keeps_the_same_decision() {
        assert_eq!(
            decide_power_actions(0, true).unwrap(),
            PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::BestPowerEfficiency),
            }
        );
    }

    #[test]
    fn ac_without_game_uses_balanced_plan_and_mode() {
        assert_eq!(
            decide_power_actions(1, false).unwrap(),
            PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            }
        );
    }

    #[test]
    fn ac_with_game_uses_ultimate_plan_and_leaves_mode_unchanged() {
        assert_eq!(
            decide_power_actions(1, true).unwrap(),
            PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            }
        );
    }

    #[test]
    fn rejects_invalid_ac_line_status_for_power_decisions() {
        assert!(matches!(
            decide_power_actions(255, false),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData
        ));
    }
}
