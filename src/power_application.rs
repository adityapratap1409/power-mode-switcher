use std::io;

use windows_sys::core::GUID;

use crate::power_management::{PowerDecision, guids_equal, power_mode_guid, power_plan_guid};

pub(crate) trait PowerSettingsBackend {
    fn read_active_power_plan(&mut self) -> io::Result<GUID>;
    fn read_ac_power_mode(&mut self) -> io::Result<GUID>;
    fn read_dc_power_mode(&mut self) -> io::Result<GUID>;

    fn set_active_power_plan(&mut self, value: &GUID) -> io::Result<()>;
    fn set_ac_power_mode(&mut self, value: &GUID) -> io::Result<()>;
    fn set_dc_power_mode(&mut self, value: &GUID) -> io::Result<()>;
}

enum SettingApplyOutcome {
    Applied,
    Unchanged,
    OwnershipRelinquished,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum OwnershipState {
    #[default]
    NeverOwned,
    Owned,
    Relinquished,
    Restored,
}

#[derive(Default)]
struct PowerSettingState {
    original_value: Option<GUID>,
    last_applied_value: Option<GUID>,
    ownership: OwnershipState,
}

impl PowerSettingState {
    fn relinquish_ownership(&mut self) {
        self.ownership = OwnershipState::Relinquished;
    }
}

#[derive(Default)]
pub(crate) struct PowerApplicationErrors {
    pub(crate) active_power_plan: Option<io::Error>,
    pub(crate) ac_power_mode: Option<io::Error>,
    pub(crate) dc_power_mode: Option<io::Error>,
    pub(crate) mode_source: Option<io::Error>,
}

#[derive(Default)]
pub(crate) struct PowerApplicationReport {
    pub(crate) errors: PowerApplicationErrors,
    pub(crate) ownership_relinquished: PowerSettingFlags,
}

impl PowerApplicationErrors {
    fn set(&mut self, setting: PowerSetting, error: io::Error) {
        match setting {
            PowerSetting::ActivePowerPlan => self.active_power_plan = Some(error),
            PowerSetting::AcPowerMode => self.ac_power_mode = Some(error),
            PowerSetting::DcPowerMode => self.dc_power_mode = Some(error),
        }
    }
}

#[derive(Default)]
pub(crate) struct PowerSettingFlags {
    pub(crate) active_power_plan: bool,
    pub(crate) ac_power_mode: bool,
    pub(crate) dc_power_mode: bool,
}

#[derive(Default)]
pub(crate) struct PowerRestoreReport {
    pub(crate) errors: PowerApplicationErrors,
    pub(crate) skipped_external_changes: PowerSettingFlags,
}

#[derive(Clone, Copy)]
enum PowerSetting {
    ActivePowerPlan,
    AcPowerMode,
    DcPowerMode,
}

const ALL_SETTINGS: [PowerSetting; 3] = [
    PowerSetting::ActivePowerPlan,
    PowerSetting::AcPowerMode,
    PowerSetting::DcPowerMode,
];

pub(crate) struct PowerApplication<B> {
    backend: B,
    active_power_plan: PowerSettingState,
    ac_power_mode: PowerSettingState,
    dc_power_mode: PowerSettingState,
}

impl<B: PowerSettingsBackend> PowerApplication<B> {
    pub(crate) fn new(backend: B) -> Self {
        Self {
            backend,
            active_power_plan: PowerSettingState::default(),
            ac_power_mode: PowerSettingState::default(),
            dc_power_mode: PowerSettingState::default(),
        }
    }

    pub(crate) fn read_current_active_power_plan(&mut self) -> io::Result<GUID> {
        self.backend.read_active_power_plan()
    }

    pub(crate) fn read_current_ac_power_mode(&mut self) -> io::Result<GUID> {
        self.backend.read_ac_power_mode()
    }

    pub(crate) fn read_current_dc_power_mode(&mut self) -> io::Result<GUID> {
        self.backend.read_dc_power_mode()
    }

    pub(crate) fn capture_baseline(&mut self) -> PowerApplicationErrors {
        let mut errors = PowerApplicationErrors::default();
        for setting in ALL_SETTINGS {
            if let Some(error) = self.capture_setting_baseline(setting) {
                errors.set(setting, error);
            }
        }
        errors
    }

    pub(crate) fn baseline_capture_status(&self) -> PowerSettingFlags {
        PowerSettingFlags {
            active_power_plan: self.active_power_plan.original_value.is_some(),
            ac_power_mode: self.ac_power_mode.original_value.is_some(),
            dc_power_mode: self.dc_power_mode.original_value.is_some(),
        }
    }

    pub(crate) fn apply_decision(
        &mut self,
        decision: PowerDecision,
        ac_line_status: u8,
    ) -> PowerApplicationReport {
        let selected_settings = PowerSettingFlags {
            active_power_plan: true,
            ac_power_mode: decision.mode.is_some() && ac_line_status == 1,
            dc_power_mode: decision.mode.is_some() && ac_line_status == 0,
        };
        self.apply_selected_settings(decision, ac_line_status, &selected_settings)
    }

    pub(crate) fn apply_selected_settings(
        &mut self,
        decision: PowerDecision,
        ac_line_status: u8,
        selected_settings: &PowerSettingFlags,
    ) -> PowerApplicationReport {
        let mut report = PowerApplicationReport::default();

        if selected_settings.active_power_plan {
            match self.apply_setting(
                PowerSetting::ActivePowerPlan,
                power_plan_guid(decision.plan),
            ) {
                Ok(SettingApplyOutcome::OwnershipRelinquished) => report
                    .ownership_relinquished
                    .set(PowerSetting::ActivePowerPlan),
                Ok(SettingApplyOutcome::Applied | SettingApplyOutcome::Unchanged) => {}
                Err(error) => report.errors.set(PowerSetting::ActivePowerPlan, error),
            }
        }

        if let Some(mode) = decision.mode {
            let mode_guid = power_mode_guid(mode);
            let setting = match ac_line_status {
                1 if selected_settings.ac_power_mode => Some(PowerSetting::AcPowerMode),
                0 if selected_settings.dc_power_mode => Some(PowerSetting::DcPowerMode),
                0 | 1 => None,
                status => {
                    report.errors.mode_source = Some(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!(
                            "Cannot select a configured power mode for AC line status {status}"
                        ),
                    ));
                    None
                }
            };

            if let Some(setting) = setting {
                match self.apply_setting(setting, mode_guid) {
                    Ok(SettingApplyOutcome::OwnershipRelinquished) => {
                        report.ownership_relinquished.set(setting);
                    }
                    Ok(SettingApplyOutcome::Applied | SettingApplyOutcome::Unchanged) => {}
                    Err(error) => report.errors.set(setting, error),
                }
            }
        }

        report
    }

    pub(crate) fn restore(&mut self) -> PowerRestoreReport {
        let mut report = PowerRestoreReport::default();
        for setting in ALL_SETTINGS {
            match self.restore_setting(setting) {
                Ok(true) => report.skipped_external_changes.set(setting),
                Ok(false) => {}
                Err(error) => report.errors.set(setting, error),
            }
        }
        report
    }

    fn capture_setting_baseline(&mut self, setting: PowerSetting) -> Option<io::Error> {
        if self.state(setting).original_value.is_some() {
            return None;
        }

        match read_setting(&mut self.backend, setting) {
            Ok(value) => {
                self.state_mut(setting).original_value = Some(value);
                None
            }
            Err(error) => Some(error),
        }
    }

    fn apply_setting(
        &mut self,
        setting: PowerSetting,
        desired_value: GUID,
    ) -> io::Result<SettingApplyOutcome> {
        if self.state(setting).ownership == OwnershipState::Relinquished {
            return Ok(SettingApplyOutcome::OwnershipRelinquished);
        }

        if self.state(setting).original_value.is_none()
            && let Some(error) = self.capture_setting_baseline(setting)
        {
            return Err(error);
        }

        let current_value = read_setting(&mut self.backend, setting)?;
        let state = self.state(setting);
        match state.ownership {
            OwnershipState::Owned => {
                let Some(last_applied_value) = state.last_applied_value else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Owned power setting is missing its last applied value",
                    ));
                };
                if !guids_equal(&current_value, &last_applied_value) {
                    self.state_mut(setting).relinquish_ownership();
                    return Ok(SettingApplyOutcome::OwnershipRelinquished);
                }
            }
            OwnershipState::NeverOwned | OwnershipState::Restored => {
                let Some(original_value) = state.original_value else {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        "Power setting is missing its original value",
                    ));
                };
                if !guids_equal(&current_value, &original_value) {
                    self.state_mut(setting).relinquish_ownership();
                    return Ok(SettingApplyOutcome::OwnershipRelinquished);
                }
            }
            OwnershipState::Relinquished => {
                return Ok(SettingApplyOutcome::OwnershipRelinquished);
            }
        }

        if guids_equal(&current_value, &desired_value) {
            return Ok(SettingApplyOutcome::Unchanged);
        }

        set_setting(&mut self.backend, setting, &desired_value)?;
        let state = self.state_mut(setting);
        state.last_applied_value = Some(desired_value);
        state.ownership = OwnershipState::Owned;
        Ok(SettingApplyOutcome::Applied)
    }

    fn restore_setting(&mut self, setting: PowerSetting) -> io::Result<bool> {
        let state = self.state(setting);
        if state.ownership != OwnershipState::Owned {
            return Ok(false);
        }

        let Some(original_value) = state.original_value else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Power setting is marked as changed without an original value",
            ));
        };
        let Some(last_applied_value) = state.last_applied_value else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                "Power setting is marked as changed without a last applied value",
            ));
        };

        let current_value = read_setting(&mut self.backend, setting)?;
        if !guids_equal(&current_value, &last_applied_value) {
            self.state_mut(setting).relinquish_ownership();
            return Ok(true);
        }

        if !guids_equal(&original_value, &last_applied_value) {
            set_setting(&mut self.backend, setting, &original_value)?;
        }
        self.state_mut(setting).ownership = OwnershipState::Restored;
        Ok(false)
    }

    fn state(&self, setting: PowerSetting) -> &PowerSettingState {
        match setting {
            PowerSetting::ActivePowerPlan => &self.active_power_plan,
            PowerSetting::AcPowerMode => &self.ac_power_mode,
            PowerSetting::DcPowerMode => &self.dc_power_mode,
        }
    }

    fn state_mut(&mut self, setting: PowerSetting) -> &mut PowerSettingState {
        match setting {
            PowerSetting::ActivePowerPlan => &mut self.active_power_plan,
            PowerSetting::AcPowerMode => &mut self.ac_power_mode,
            PowerSetting::DcPowerMode => &mut self.dc_power_mode,
        }
    }
}

impl PowerSettingFlags {
    fn set(&mut self, setting: PowerSetting) {
        match setting {
            PowerSetting::ActivePowerPlan => self.active_power_plan = true,
            PowerSetting::AcPowerMode => self.ac_power_mode = true,
            PowerSetting::DcPowerMode => self.dc_power_mode = true,
        }
    }
}

fn read_setting(
    backend: &mut impl PowerSettingsBackend,
    setting: PowerSetting,
) -> io::Result<GUID> {
    match setting {
        PowerSetting::ActivePowerPlan => backend.read_active_power_plan(),
        PowerSetting::AcPowerMode => backend.read_ac_power_mode(),
        PowerSetting::DcPowerMode => backend.read_dc_power_mode(),
    }
}

fn set_setting(
    backend: &mut impl PowerSettingsBackend,
    setting: PowerSetting,
    value: &GUID,
) -> io::Result<()> {
    match setting {
        PowerSetting::ActivePowerPlan => backend.set_active_power_plan(value),
        PowerSetting::AcPowerMode => backend.set_ac_power_mode(value),
        PowerSetting::DcPowerMode => backend.set_dc_power_mode(value),
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    use windows_sys::core::GUID;

    use crate::power_management::{
        PowerDecision, PowerMode, PowerPlan, guids_equal, power_mode_guid, power_plan_guid,
    };

    use super::{
        OwnershipState, PowerApplication, PowerApplicationErrors, PowerApplicationReport,
        PowerRestoreReport, PowerSetting, PowerSettingsBackend,
    };

    const ORIGINAL_PLAN: GUID = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f001);
    const ORIGINAL_AC_MODE: GUID = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f002);
    const ORIGINAL_DC_MODE: GUID = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f003);
    const EXTERNAL_VALUE: GUID = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f004);

    struct MockState {
        values: [GUID; 3],
        read_failures: [bool; 3],
        setter_failures: [bool; 3],
        read_counts: [usize; 3],
        setter_counts: [usize; 3],
    }

    impl MockState {
        fn new() -> Self {
            Self {
                values: [ORIGINAL_PLAN, ORIGINAL_AC_MODE, ORIGINAL_DC_MODE],
                read_failures: [false; 3],
                setter_failures: [false; 3],
                read_counts: [0; 3],
                setter_counts: [0; 3],
            }
        }
    }

    #[derive(Clone)]
    struct MockBackend(Rc<RefCell<MockState>>);

    impl MockBackend {
        fn read(&mut self, setting: PowerSetting) -> io::Result<GUID> {
            let mut state = self.0.borrow_mut();
            let index = index(setting);
            state.read_counts[index] += 1;
            if state.read_failures[index] {
                return Err(io::Error::other(format!("read failed for {index}")));
            }
            Ok(state.values[index])
        }

        fn set(&mut self, setting: PowerSetting, value: &GUID) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            let index = index(setting);
            state.setter_counts[index] += 1;
            if state.setter_failures[index] {
                return Err(io::Error::other(format!("set failed for {index}")));
            }
            state.values[index] = *value;
            Ok(())
        }
    }

    impl PowerSettingsBackend for MockBackend {
        fn read_active_power_plan(&mut self) -> io::Result<GUID> {
            self.read(PowerSetting::ActivePowerPlan)
        }

        fn read_ac_power_mode(&mut self) -> io::Result<GUID> {
            self.read(PowerSetting::AcPowerMode)
        }

        fn read_dc_power_mode(&mut self) -> io::Result<GUID> {
            self.read(PowerSetting::DcPowerMode)
        }

        fn set_active_power_plan(&mut self, value: &GUID) -> io::Result<()> {
            self.set(PowerSetting::ActivePowerPlan, value)
        }

        fn set_ac_power_mode(&mut self, value: &GUID) -> io::Result<()> {
            self.set(PowerSetting::AcPowerMode, value)
        }

        fn set_dc_power_mode(&mut self, value: &GUID) -> io::Result<()> {
            self.set(PowerSetting::DcPowerMode, value)
        }
    }

    fn application() -> (PowerApplication<MockBackend>, Rc<RefCell<MockState>>) {
        let state = Rc::new(RefCell::new(MockState::new()));
        (PowerApplication::new(MockBackend(state.clone())), state)
    }

    fn ac_balanced_decision() -> PowerDecision {
        PowerDecision {
            plan: PowerPlan::Balanced,
            mode: Some(PowerMode::Balanced),
        }
    }

    fn index(setting: PowerSetting) -> usize {
        match setting {
            PowerSetting::ActivePowerPlan => 0,
            PowerSetting::AcPowerMode => 1,
            PowerSetting::DcPowerMode => 2,
        }
    }

    fn errors_are_empty(errors: &PowerApplicationErrors) -> bool {
        errors.active_power_plan.is_none()
            && errors.ac_power_mode.is_none()
            && errors.dc_power_mode.is_none()
            && errors.mode_source.is_none()
    }

    fn application_report_is_clean(report: &PowerApplicationReport) -> bool {
        errors_are_empty(&report.errors)
            && !report.ownership_relinquished.active_power_plan
            && !report.ownership_relinquished.ac_power_mode
            && !report.ownership_relinquished.dc_power_mode
    }

    fn assert_setting_value(
        state: &Rc<RefCell<MockState>>,
        setting: PowerSetting,
        expected: &GUID,
    ) {
        assert!(guids_equal(
            &state.borrow().values[index(setting)],
            expected
        ));
    }

    #[test]
    fn captures_all_original_values_successfully() {
        let (mut application, _) = application();

        let errors = application.capture_baseline();

        assert!(errors_are_empty(&errors));
        assert!(guids_equal(
            &application.active_power_plan.original_value.unwrap(),
            &ORIGINAL_PLAN
        ));
        assert!(guids_equal(
            &application.ac_power_mode.original_value.unwrap(),
            &ORIGINAL_AC_MODE
        ));
        assert!(guids_equal(
            &application.dc_power_mode.original_value.unwrap(),
            &ORIGINAL_DC_MODE
        ));
    }

    #[test]
    fn baseline_read_failures_are_independent() {
        let (mut application, state) = application();
        {
            let mut state = state.borrow_mut();
            state.read_failures[0] = true;
            state.read_failures[2] = true;
        }

        let errors = application.capture_baseline();

        assert!(errors.active_power_plan.is_some());
        assert!(errors.ac_power_mode.is_none());
        assert!(errors.dc_power_mode.is_some());
        assert!(application.active_power_plan.original_value.is_none());
        assert!(application.ac_power_mode.original_value.is_some());
        assert!(application.dc_power_mode.original_value.is_none());
    }

    #[test]
    fn later_baseline_capture_does_not_overwrite_successful_original_values() {
        let (mut application, state) = application();
        assert!(errors_are_empty(&application.capture_baseline()));
        {
            let mut state = state.borrow_mut();
            state.values = [EXTERNAL_VALUE; 3];
        }

        assert!(errors_are_empty(&application.capture_baseline()));

        assert!(guids_equal(
            &application.active_power_plan.original_value.unwrap(),
            &ORIGINAL_PLAN
        ));
        assert!(guids_equal(
            &application.ac_power_mode.original_value.unwrap(),
            &ORIGINAL_AC_MODE
        ));
        assert!(guids_equal(
            &application.dc_power_mode.original_value.unwrap(),
            &ORIGINAL_DC_MODE
        ));
        assert_eq!(state.borrow().read_counts, [1; 3]);
    }

    #[test]
    fn matching_settings_are_not_written_or_claimed() {
        let (mut application, state) = application();
        {
            let mut state = state.borrow_mut();
            state.values[0] = power_plan_guid(PowerPlan::Balanced);
            state.values[1] = power_mode_guid(PowerMode::Balanced);
        }

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(application_report_is_clean(&report));
        assert_eq!(state.borrow().setter_counts, [0; 3]);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::NeverOwned
        );
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::NeverOwned
        );
    }

    #[test]
    fn plan_and_ac_mode_are_applied_independently() {
        let (mut application, state) = application();

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(application_report_is_clean(&report));
        assert_setting_value(
            &state,
            PowerSetting::ActivePowerPlan,
            &power_plan_guid(PowerPlan::Balanced),
        );
        assert_setting_value(
            &state,
            PowerSetting::AcPowerMode,
            &power_mode_guid(PowerMode::Balanced),
        );
        assert_setting_value(&state, PowerSetting::DcPowerMode, &ORIGINAL_DC_MODE);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Owned
        );
        assert_eq!(application.ac_power_mode.ownership, OwnershipState::Owned);
        assert_eq!(
            application.dc_power_mode.ownership,
            OwnershipState::NeverOwned
        );
    }

    #[test]
    fn none_mode_does_not_read_write_or_claim_either_configured_mode() {
        let (mut application, state) = application();
        let decision = PowerDecision {
            plan: PowerPlan::UltimatePerformance,
            mode: None,
        };

        let report = application.apply_decision(decision, 1);

        assert!(application_report_is_clean(&report));
        assert_eq!(state.borrow().read_counts[1..], [0, 0]);
        assert_eq!(state.borrow().setter_counts[1..], [0, 0]);
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::NeverOwned
        );
        assert_eq!(
            application.dc_power_mode.ownership,
            OwnershipState::NeverOwned
        );
    }

    #[test]
    fn failed_setters_do_not_claim_ownership() {
        let (mut application, state) = application();
        {
            let mut state = state.borrow_mut();
            state.setter_failures[0] = true;
            state.setter_failures[1] = true;
        }

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_some());
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::NeverOwned
        );
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::NeverOwned
        );
        assert!(application.active_power_plan.last_applied_value.is_none());
        assert!(application.ac_power_mode.last_applied_value.is_none());
    }

    #[test]
    fn setting_with_unavailable_baseline_is_not_written() {
        let (mut application, state) = application();
        state.borrow_mut().read_failures[0] = true;

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 1, 0]);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::NeverOwned
        );
        assert_eq!(application.ac_power_mode.ownership, OwnershipState::Owned);
    }

    #[test]
    fn successful_setting_remains_owned_when_another_setting_fails() {
        let (mut application, state) = application();
        state.borrow_mut().setter_failures[1] = true;

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(report.errors.active_power_plan.is_none());
        assert!(report.errors.ac_power_mode.is_some());
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Owned
        );
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::NeverOwned
        );
    }

    #[test]
    fn failed_operation_can_be_retried_with_the_same_decision() {
        let (mut application, state) = application();
        state.borrow_mut().setter_failures[1] = true;

        let first_report = application.apply_decision(ac_balanced_decision(), 1);
        assert!(first_report.errors.ac_power_mode.is_some());

        state.borrow_mut().setter_failures[1] = false;
        let retry_report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(application_report_is_clean(&retry_report));
        assert_eq!(state.borrow().setter_counts, [1, 2, 0]);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Owned
        );
        assert_eq!(application.ac_power_mode.ownership, OwnershipState::Owned);
    }

    #[test]
    fn externally_changed_owned_setting_is_relinquished_while_others_apply() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        state.borrow_mut().values[0] = EXTERNAL_VALUE;
        let later_decision = PowerDecision {
            plan: PowerPlan::UltimatePerformance,
            mode: Some(PowerMode::BestPerformance),
        };

        let report = application.apply_decision(later_decision, 1);

        assert!(errors_are_empty(&report.errors));
        assert!(report.ownership_relinquished.active_power_plan);
        assert!(!report.ownership_relinquished.ac_power_mode);
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_setting_value(
            &state,
            PowerSetting::AcPowerMode,
            &power_mode_guid(PowerMode::BestPerformance),
        );
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );
        assert!(guids_equal(
            &application.active_power_plan.last_applied_value.unwrap(),
            &power_plan_guid(PowerPlan::Balanced)
        ));
        assert!(guids_equal(
            &application.active_power_plan.original_value.unwrap(),
            &ORIGINAL_PLAN
        ));

        let next_report = application.apply_decision(ac_balanced_decision(), 1);
        assert!(errors_are_empty(&next_report.errors));
        assert!(next_report.ownership_relinquished.active_power_plan);
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );

        let later_report = application.apply_decision(later_decision, 1);
        assert!(errors_are_empty(&later_report.errors));
        assert!(later_report.ownership_relinquished.active_power_plan);
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );

        application.restore();

        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_eq!(state.borrow().setter_counts[0], 1);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );
    }

    #[test]
    fn external_change_after_baseline_capture_prevents_first_write() {
        let (mut application, state) = application();
        assert!(errors_are_empty(&application.capture_baseline()));
        state.borrow_mut().values[0] = EXTERNAL_VALUE;

        let report = application.apply_decision(ac_balanced_decision(), 1);

        assert!(errors_are_empty(&report.errors));
        assert!(report.ownership_relinquished.active_power_plan);
        assert_eq!(state.borrow().setter_counts, [0, 1, 0]);
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );
        assert!(guids_equal(
            &application.active_power_plan.original_value.unwrap(),
            &ORIGINAL_PLAN
        ));
        assert!(application.active_power_plan.last_applied_value.is_none());
        assert_eq!(application.ac_power_mode.ownership, OwnershipState::Owned);
    }

    #[test]
    fn owned_setting_matching_last_value_can_follow_a_later_decision() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        let later_decision = PowerDecision {
            plan: PowerPlan::UltimatePerformance,
            mode: Some(PowerMode::BestPerformance),
        };

        let report = application.apply_decision(later_decision, 1);

        assert!(application_report_is_clean(&report));
        assert_eq!(state.borrow().setter_counts, [2, 2, 0]);
        assert_setting_value(
            &state,
            PowerSetting::ActivePowerPlan,
            &power_plan_guid(PowerPlan::UltimatePerformance),
        );
        assert_setting_value(
            &state,
            PowerSetting::AcPowerMode,
            &power_mode_guid(PowerMode::BestPerformance),
        );
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Owned
        );
        assert_eq!(application.ac_power_mode.ownership, OwnershipState::Owned);
    }

    #[test]
    fn restore_only_writes_settings_changed_by_this_component() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));

        let report = application.restore();

        assert!(errors_are_empty(&report.errors));
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &ORIGINAL_PLAN);
        assert_setting_value(&state, PowerSetting::AcPowerMode, &ORIGINAL_AC_MODE);
        assert_setting_value(&state, PowerSetting::DcPowerMode, &ORIGINAL_DC_MODE);
        assert_eq!(state.borrow().setter_counts, [2, 2, 0]);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Restored
        );
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::Restored
        );
    }

    #[test]
    fn restoration_is_skipped_when_a_setting_changed_externally() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        state.borrow_mut().values[0] = EXTERNAL_VALUE;

        let report = application.restore();

        assert!(report.errors.active_power_plan.is_none());
        assert!(report.skipped_external_changes.active_power_plan);
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &EXTERNAL_VALUE);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Relinquished
        );
    }

    #[test]
    fn restoration_continues_after_an_individual_setting_fails() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        state.borrow_mut().setter_failures[0] = true;

        let report = application.restore();

        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_none());
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Owned
        );
        assert_eq!(
            application.ac_power_mode.ownership,
            OwnershipState::Restored
        );
        assert_setting_value(&state, PowerSetting::AcPowerMode, &ORIGINAL_AC_MODE);
    }

    #[test]
    fn failed_restoration_can_be_retried() {
        let (mut application, state) = application();
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        state.borrow_mut().setter_failures[0] = true;
        assert!(application.restore().errors.active_power_plan.is_some());

        state.borrow_mut().setter_failures[0] = false;
        let retry = application.restore();

        assert!(errors_are_empty(&retry.errors));
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &ORIGINAL_PLAN);
        assert_eq!(
            application.active_power_plan.ownership,
            OwnershipState::Restored
        );
        assert_eq!(state.borrow().setter_counts, [3, 2, 0]);
    }

    #[test]
    fn unknown_original_guids_are_restored_without_enum_conversion() {
        let (mut application, state) = application();
        assert!(errors_are_empty(&application.capture_baseline()));
        assert!(application_report_is_clean(
            &application.apply_decision(ac_balanced_decision(), 1)
        ));
        let battery_decision = PowerDecision {
            plan: PowerPlan::Balanced,
            mode: Some(PowerMode::BestPowerEfficiency),
        };
        assert!(application_report_is_clean(
            &application.apply_decision(battery_decision, 0)
        ));

        let report = application.restore();

        assert!(errors_are_empty(&report.errors));
        assert_setting_value(&state, PowerSetting::ActivePowerPlan, &ORIGINAL_PLAN);
        assert_setting_value(&state, PowerSetting::AcPowerMode, &ORIGINAL_AC_MODE);
        assert_setting_value(&state, PowerSetting::DcPowerMode, &ORIGINAL_DC_MODE);
    }

    #[test]
    fn invalid_mode_source_does_not_prevent_plan_application() {
        let (mut application, state) = application();

        let report = application.apply_decision(ac_balanced_decision(), 255);

        assert!(report.errors.active_power_plan.is_none());
        assert!(report.errors.mode_source.is_some());
        assert_setting_value(
            &state,
            PowerSetting::ActivePowerPlan,
            &power_plan_guid(PowerPlan::Balanced),
        );
        assert_eq!(state.borrow().read_counts[1..], [0, 0]);
    }

    #[test]
    fn restore_report_can_be_empty() {
        let (mut application, _) = application();

        let report: PowerRestoreReport = application.restore();

        assert!(errors_are_empty(&report.errors));
        assert!(!report.skipped_external_changes.active_power_plan);
        assert!(!report.skipped_external_changes.ac_power_mode);
        assert!(!report.skipped_external_changes.dc_power_mode);
    }
}
