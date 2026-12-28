#[cfg(windows)]
use std::io;
#[cfg(windows)]
use std::time::{Duration, Instant};

use crate::game_application::GamePickerApplication;
#[cfg(windows)]
use crate::game_library::GameId;
#[cfg(windows)]
use crate::game_process_monitor::{GameProcessMonitor, ProcessScanResult};
use crate::launcher_detection::{KnownLauncher, detect_known_launcher};
#[cfg(windows)]
use crate::power_application::{
    PowerApplication, PowerApplicationErrors, PowerApplicationReport, PowerRestoreReport,
    PowerSettingFlags,
};
#[cfg(windows)]
use crate::power_coordinator::PowerCoordinator;
#[cfg(windows)]
use crate::power_management::{
    PowerDecision, decide_power_actions, describe_power_mode_guid, describe_power_plan_guid,
    get_system_power_status, power_mode_guid, power_plan_guid,
};
#[cfg(all(windows, not(test)))]
use crate::windows_power_backend::WindowsPowerSettingsBackend;
#[cfg(windows)]
use windows_sys::core::GUID;

#[cfg(all(windows, not(test)))]
type AppPowerSettingsBackend = WindowsPowerSettingsBackend;
#[cfg(all(windows, test))]
type AppPowerSettingsBackend = tests::MockPowerSettingsBackend;

const TWO_COLUMN_MIN_WIDTH: f32 = 960.0;
const WIDE_COLUMN_GAP_MIN: f32 = 20.0;
const WIDE_COLUMN_GAP_MAX: f32 = 28.0;

#[cfg(windows)]
#[derive(Default)]
struct SettingReadState {
    latest_value: Option<GUID>,
    latest_error: Option<String>,
}

#[cfg(windows)]
impl SettingReadState {
    fn record(&mut self, result: io::Result<GUID>) {
        match result {
            Ok(value) => {
                self.latest_value = Some(value);
                self.latest_error = None;
            }
            Err(error) => {
                self.latest_error = Some(error.to_string());
            }
        }
    }

    fn display(&self, describe: impl FnOnce(&GUID) -> String) -> String {
        match (&self.latest_value, &self.latest_error) {
            (Some(value), Some(_)) => {
                format!("{} (stale; refresh failed)", describe(value))
            }
            (Some(value), None) => describe(value),
            (None, Some(_)) => "Unavailable (refresh failed)".to_owned(),
            (None, None) => "Waiting for first reading".to_owned(),
        }
    }
}

#[cfg(windows)]
fn compare_actual_setting(
    actual: &SettingReadState,
    target: ComparisonTarget,
) -> PowerSettingComparison {
    match target {
        ComparisonTarget::IntentionallyUnchanged => PowerSettingComparison::IntentionallyUnchanged,
        ComparisonTarget::NotTargeted => PowerSettingComparison::NotTargeted,
        ComparisonTarget::NoCurrentDecision => PowerSettingComparison::NoCurrentDecision,
        ComparisonTarget::Desired(desired) => {
            let Some(actual_value) = actual.latest_value else {
                return if actual.latest_error.is_some() {
                    PowerSettingComparison::Unavailable
                } else {
                    PowerSettingComparison::WaitingForReading
                };
            };
            let matches = crate::power_management::guids_equal(&actual_value, &desired);
            match (actual.latest_error.is_some(), matches) {
                (true, true) => PowerSettingComparison::StaleMatch,
                (true, false) => PowerSettingComparison::StaleDiffers,
                (false, true) => PowerSettingComparison::Matches,
                (false, false) => PowerSettingComparison::Differs,
            }
        }
    }
}

#[cfg(windows)]
fn configured_mode_target(
    decision: Option<PowerDecision>,
    ac_line_status: Option<u8>,
    configured_for_ac: bool,
) -> ComparisonTarget {
    let Some(decision) = decision else {
        return ComparisonTarget::NoCurrentDecision;
    };
    let Some(mode) = decision.mode else {
        return ComparisonTarget::IntentionallyUnchanged;
    };
    match (ac_line_status, configured_for_ac) {
        (Some(1), true) | (Some(0), false) => ComparisonTarget::Desired(power_mode_guid(mode)),
        (Some(0 | 1), _) => ComparisonTarget::NotTargeted,
        _ => ComparisonTarget::NoCurrentDecision,
    }
}

#[cfg(windows)]
fn comparison_color(
    ui: &eframe::egui::Ui,
    comparison: PowerSettingComparison,
) -> eframe::egui::Color32 {
    match comparison {
        PowerSettingComparison::Matches => eframe::egui::Color32::from_rgb(125, 190, 145),
        PowerSettingComparison::Differs => ui.visuals().error_fg_color,
        PowerSettingComparison::StaleMatch
        | PowerSettingComparison::StaleDiffers
        | PowerSettingComparison::Unavailable
        | PowerSettingComparison::WaitingForReading => ui.visuals().warn_fg_color,
        PowerSettingComparison::IntentionallyUnchanged
        | PowerSettingComparison::NotTargeted
        | PowerSettingComparison::NoCurrentDecision => ui.visuals().text_color(),
    }
}

#[cfg(windows)]
#[derive(Default)]
struct ActualPowerSettingsReadings {
    active_power_plan: SettingReadState,
    ac_power_mode: SettingReadState,
    dc_power_mode: SettingReadState,
    last_refresh: Option<Instant>,
}

#[cfg(windows)]
impl ActualPowerSettingsReadings {
    fn has_refresh_errors(&self) -> bool {
        self.active_power_plan.latest_error.is_some()
            || self.ac_power_mode.latest_error.is_some()
            || self.dc_power_mode.latest_error.is_some()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum ProcessScanStatus {
    Pending,
    Failed,
    Unavailable,
    Complete { running_game_count: usize },
}

fn derive_process_scan_status(
    monitor_available: bool,
    has_error: bool,
    expected_revision: Option<u64>,
    scan_revision: Option<u64>,
    current_revision: Option<u64>,
    running_game_count: Option<usize>,
) -> ProcessScanStatus {
    if has_error {
        return ProcessScanStatus::Failed;
    }
    if !monitor_available {
        return ProcessScanStatus::Unavailable;
    }

    match (
        expected_revision,
        scan_revision,
        current_revision,
        running_game_count,
    ) {
        (Some(expected), Some(scan), Some(current), Some(count))
            if expected == scan && scan == current =>
        {
            ProcessScanStatus::Complete {
                running_game_count: count,
            }
        }
        _ => ProcessScanStatus::Pending,
    }
}

#[cfg(windows)]
const POWER_STATUS_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(windows)]
const ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(windows)]
const POWER_APPLICATION_RETRY_INTERVAL: Duration = Duration::from_secs(5);
#[cfg(windows)]
const UNAVAILABLE_POWER_PLAN_RECHECK_INTERVAL: Duration = Duration::from_secs(60);

#[cfg(windows)]
#[derive(Clone, Copy, Debug)]
struct PendingPowerDecision {
    decision: PowerDecision,
    inputs: (u8, bool),
    selection_revision: u64,
}

#[cfg(windows)]
#[derive(Default)]
struct PowerRetryDeadlines {
    active_power_plan: Option<Instant>,
    ac_power_mode: Option<Instant>,
    dc_power_mode: Option<Instant>,
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
struct DashboardDiagnostic {
    source: &'static str,
    message: String,
}

#[cfg(windows)]
#[derive(Debug, PartialEq, Eq)]
struct PendingPowerRetry {
    setting: &'static str,
    remaining: Duration,
}

#[cfg(windows)]
#[derive(Clone, Copy)]
enum ComparisonTarget {
    Desired(GUID),
    IntentionallyUnchanged,
    NotTargeted,
    NoCurrentDecision,
}

#[cfg(windows)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum PowerSettingComparison {
    Matches,
    Differs,
    StaleMatch,
    StaleDiffers,
    IntentionallyUnchanged,
    NotTargeted,
    Unavailable,
    WaitingForReading,
    NoCurrentDecision,
}

#[cfg(windows)]
impl PowerSettingComparison {
    fn label(self) -> &'static str {
        match self {
            Self::Matches => "Matches desired",
            Self::Differs => "Differs from desired",
            Self::StaleMatch => "Stale; last known value matched",
            Self::StaleDiffers => "Stale; last known value differed",
            Self::IntentionallyUnchanged => "Intentionally unchanged",
            Self::NotTargeted => "Not targeted (inactive source)",
            Self::Unavailable => "Unavailable",
            Self::WaitingForReading => "Waiting for Windows reading",
            Self::NoCurrentDecision => "No current desired target",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FeedbackKind {
    Added,
    SelectionChanged,
    Duplicate,
    Removed,
    Error,
}

impl FeedbackKind {
    fn label(self) -> &'static str {
        match self {
            Self::Added => "Added",
            Self::SelectionChanged => "Selection",
            Self::Duplicate => "Duplicate",
            Self::Removed => "Removed",
            Self::Error => "Error",
        }
    }

    fn is_error(self) -> bool {
        self == Self::Error
    }
}

pub struct PowerModeSwitcherApp {
    game_picker_application: GamePickerApplication,
    feedback: Option<(FeedbackKind, String)>,
    xbox_search: String,
    pending_launcher_confirmation: Option<(std::path::PathBuf, KnownLauncher)>,
    #[cfg(windows)]
    #[allow(dead_code)]
    power_application: PowerApplication<AppPowerSettingsBackend>,
    #[cfg(windows)]
    #[allow(dead_code)]
    baseline_capture_errors: PowerApplicationErrors,
    #[cfg(windows)]
    latest_power_application_report: Option<PowerApplicationReport>,
    #[cfg(windows)]
    power_coordinator: PowerCoordinator,
    #[cfg(windows)]
    process_monitor: Option<GameProcessMonitor>,
    #[cfg(windows)]
    expected_process_selection_revision: Option<u64>,
    #[cfg(windows)]
    latest_running_game_ids: Option<Vec<GameId>>,
    #[cfg(windows)]
    latest_process_scan_revision: Option<u64>,
    #[cfg(windows)]
    latest_process_error: Option<String>,
    #[cfg(windows)]
    ac_line_status: Option<u8>,
    #[cfg(windows)]
    last_power_status_refresh: Option<Instant>,
    #[cfg(windows)]
    last_evaluated_power_inputs: Option<(u8, bool)>,
    #[cfg(windows)]
    latest_power_error: Option<String>,
    #[cfg(windows)]
    actual_power_settings: ActualPowerSettingsReadings,
    #[cfg(windows)]
    pending_power_decision: Option<PendingPowerDecision>,
    #[cfg(windows)]
    power_retry_deadlines: PowerRetryDeadlines,
    #[cfg(windows)]
    shutting_down: bool,
    #[cfg(windows)]
    latest_power_restore_report: Option<PowerRestoreReport>,
}

impl PowerModeSwitcherApp {
    #[cfg(windows)]
    fn process_scan_status(&self) -> ProcessScanStatus {
        let current_revision = self
            .process_monitor
            .as_ref()
            .map(GameProcessMonitor::selection_revision);
        let running_game_count = self.latest_running_game_ids.as_ref().map(Vec::len);

        derive_process_scan_status(
            self.process_monitor.is_some(),
            self.latest_process_error.is_some(),
            self.expected_process_selection_revision,
            self.latest_process_scan_revision,
            current_revision,
            running_game_count,
        )
    }

    #[cfg(windows)]
    fn dashboard_diagnostics(&self) -> Vec<DashboardDiagnostic> {
        collect_dashboard_diagnostics(
            self.latest_power_error.as_deref(),
            self.latest_process_error.as_deref(),
            &self.baseline_capture_errors,
            self.latest_power_application_report.as_ref(),
            &self.actual_power_settings,
        )
    }

    #[cfg(windows)]
    fn show_status_dashboard(&self, ui: &mut eframe::egui::Ui, selected_count: usize) {
        use eframe::egui::{CollapsingHeader, Frame, RichText};

        let process_status = self.process_scan_status();
        let current_revision = self
            .process_monitor
            .as_ref()
            .map(GameProcessMonitor::selection_revision);
        let pending_decision =
            current_revision.and_then(|revision| self.current_pending_decision(Some(revision)));
        let current_decision =
            current_revision.and_then(|revision| self.current_valid_power_decision(Some(revision)));
        let now = Instant::now();
        let pending_retries =
            pending_power_retries(&self.power_retry_deadlines, pending_decision, now);
        let diagnostics = self.dashboard_diagnostics();
        let power_source = match self.ac_line_status {
            Some(1) => "AC connected",
            Some(0) => "Battery",
            _ => "Unknown",
        };
        let game_detection = match process_status {
            ProcessScanStatus::Pending => "Scan pending".to_owned(),
            ProcessScanStatus::Failed => "Scan failed".to_owned(),
            ProcessScanStatus::Unavailable => "Monitor unavailable".to_owned(),
            ProcessScanStatus::Complete {
                running_game_count: _,
            } if selected_count == 0 => "No selected games; scan complete".to_owned(),
            ProcessScanStatus::Complete { running_game_count } => {
                format!("{running_game_count} of {selected_count} running")
            }
        };
        let monitor_health = match (
            self.process_monitor.is_some(),
            self.latest_process_error.is_some(),
        ) {
            (_, true) => "Issue",
            (true, false) => "OK",
            (false, false) => "Unavailable",
        };
        let baseline_health = if application_errors_present(&self.baseline_capture_errors) {
            "Issue"
        } else {
            "OK"
        };
        let settings_health = self
            .latest_power_application_report
            .as_ref()
            .is_some_and(|report| application_errors_present(&report.errors));
        let settings_health = if settings_health { "Issue" } else { "OK" };
        let actual_readings_health = if self.actual_power_settings.has_refresh_errors() {
            "Issue"
        } else {
            "OK"
        };
        let summary_color = ui.visuals().text_color();
        let issue_color = ui.visuals().error_fg_color;
        let power_status_health = match (
            self.ac_line_status.is_some(),
            self.latest_power_error.is_some(),
        ) {
            (_, true) => "Issue",
            (true, false) => "OK",
            (false, false) => "Pending",
        };
        let desired_summary = desired_power_settings_summary(
            current_decision,
            self.ac_line_status.is_some(),
            self.latest_power_error.is_some(),
            process_status,
        );
        let active_power_plan_comparison = compare_actual_setting(
            &self.actual_power_settings.active_power_plan,
            current_decision
                .map(|decision| ComparisonTarget::Desired(power_plan_guid(decision.plan)))
                .unwrap_or(ComparisonTarget::NoCurrentDecision),
        );
        let ac_power_mode_comparison = compare_actual_setting(
            &self.actual_power_settings.ac_power_mode,
            configured_mode_target(current_decision, self.ac_line_status, true),
        );
        let dc_power_mode_comparison = compare_actual_setting(
            &self.actual_power_settings.dc_power_mode,
            configured_mode_target(current_decision, self.ac_line_status, false),
        );
        let retry_summary = pending_retries
            .iter()
            .map(|retry| retry.remaining)
            .min()
            .map(|remaining| {
                format!(
                    "Automatic retry pending; next attempt {}",
                    retry_wait_description(remaining)
                )
            });

        Frame::group(ui.style()).show(ui, |ui| {
            ui.label(RichText::new("POWER STATUS").small().weak().strong());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Power source").strong());
                ui.label(power_source);
                ui.separator();
                ui.label(RichText::new("Desired power settings").strong());
                ui.label(desired_summary);
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Game detection").strong());
                ui.label(format!("{selected_count} selected - {game_detection}"));
            });
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new("Automation").strong());
                for (name, status) in [
                    ("Power status", power_status_health),
                    ("Monitor", monitor_health),
                    ("Baseline", baseline_health),
                    ("Application", settings_health),
                    ("Actual readings", actual_readings_health),
                ] {
                    let color = if status == "Issue" {
                        issue_color
                    } else {
                        summary_color
                    };
                    ui.colored_label(color, format!("{name}: {status}"));
                }
                if let Some(summary) = &retry_summary {
                    ui.colored_label(issue_color, summary);
                }
            });
            ui.label(
                RichText::new("Desired settings are not a live reading of Windows settings.")
                    .small()
                    .weak(),
            );
        });

        Frame::group(ui.style()).show(ui, |ui| {
            ui.label(RichText::new("Actual Windows settings").strong());
            ui.label(
                RichText::new(
                    "Latest Windows readings compared with the desired automation settings above.",
                )
                .small()
                .weak(),
            );
            for (name, value, comparison) in [
                (
                    "Active power plan",
                    self.actual_power_settings
                        .active_power_plan
                        .display(describe_power_plan_guid),
                    active_power_plan_comparison,
                ),
                (
                    "Configured AC power mode",
                    self.actual_power_settings
                        .ac_power_mode
                        .display(describe_power_mode_guid),
                    ac_power_mode_comparison,
                ),
                (
                    "Configured DC power mode",
                    self.actual_power_settings
                        .dc_power_mode
                        .display(describe_power_mode_guid),
                    dc_power_mode_comparison,
                ),
            ] {
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new(name).strong());
                    ui.label(value);
                    let color = comparison_color(ui, comparison);
                    ui.colored_label(color, comparison.label());
                });
            }
        });

        CollapsingHeader::new(format!("Diagnostics ({})", diagnostics.len()))
            .id_salt("power-status-diagnostics")
            .show(ui, |ui| {
                if diagnostics.is_empty() {
                    ui.label(RichText::new("No current errors.").weak());
                } else {
                    for diagnostic in &diagnostics {
                        ui.horizontal_wrapped(|ui| {
                            ui.colored_label(
                                issue_color,
                                RichText::new(format!("{}:", diagnostic.source)).strong(),
                            );
                            ui.label(&diagnostic.message);
                        });
                    }
                }

                if !pending_retries.is_empty() {
                    ui.separator();
                    ui.label("Power-setting retries are automatic; no user action is required.");
                    for retry in &pending_retries {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(RichText::new(retry.setting).strong());
                            ui.label(format!(
                                "Next attempt {}",
                                retry_wait_description(retry.remaining)
                            ));
                        });
                    }
                }
            });
        ui.add_space(6.0);
    }

    fn new(
        game_picker_application: GamePickerApplication,
        creation_context: &eframe::CreationContext<'_>,
    ) -> std::io::Result<Self> {
        creation_context
            .egui_ctx
            .set_visuals(eframe::egui::Visuals::dark());

        let mut app = Self::from_application(game_picker_application);
        #[cfg(windows)]
        {
            let monitor = GameProcessMonitor::start(
                app.game_picker_application.picker.selected_game_entries(),
                creation_context.egui_ctx.clone(),
            )?;
            app.expected_process_selection_revision = Some(monitor.selection_revision());
            app.process_monitor = Some(monitor);
        }
        Ok(app)
    }

    fn from_application(game_picker_application: GamePickerApplication) -> Self {
        #[cfg(windows)]
        {
            Self::from_application_with_backend(
                game_picker_application,
                AppPowerSettingsBackend::default(),
            )
        }

        #[cfg(not(windows))]
        Self {
            game_picker_application,
            feedback: None,
            xbox_search: String::new(),
            pending_launcher_confirmation: None,
        }
    }

    #[cfg(windows)]
    fn from_application_with_backend(
        game_picker_application: GamePickerApplication,
        backend: AppPowerSettingsBackend,
    ) -> Self {
        let mut power_application = PowerApplication::new(backend);
        let baseline_capture_errors = power_application.capture_baseline();

        Self {
            game_picker_application,
            feedback: None,
            xbox_search: String::new(),
            pending_launcher_confirmation: None,
            power_application,
            baseline_capture_errors,
            latest_power_application_report: None,
            power_coordinator: PowerCoordinator::default(),
            process_monitor: None,
            expected_process_selection_revision: None,
            latest_running_game_ids: None,
            latest_process_scan_revision: None,
            latest_process_error: None,
            ac_line_status: None,
            last_power_status_refresh: None,
            last_evaluated_power_inputs: None,
            latest_power_error: None,
            actual_power_settings: ActualPowerSettingsReadings::default(),
            pending_power_decision: None,
            power_retry_deadlines: PowerRetryDeadlines::default(),
            shutting_down: false,
            latest_power_restore_report: None,
        }
    }

    #[cfg(windows)]
    fn update_process_monitor_selection(&mut self) {
        if self.shutting_down {
            return;
        }
        let selected_games = self.game_picker_application.picker.selected_game_entries();
        self.latest_running_game_ids = None;
        self.latest_process_scan_revision = None;
        self.expected_process_selection_revision = None;
        self.last_evaluated_power_inputs = None;

        let Some(monitor) = &mut self.process_monitor else {
            return;
        };
        match monitor.update_selection(selected_games) {
            Ok(revision) => {
                self.expected_process_selection_revision = Some(revision);
                self.latest_process_error = None;
            }
            Err(error) => {
                self.latest_process_error = Some(error.to_string());
            }
        }
    }

    #[cfg(windows)]
    fn poll_process_monitor(&mut self) {
        if self.shutting_down {
            return;
        }
        let Some(monitor) = &self.process_monitor else {
            return;
        };

        let current_revision = monitor.selection_revision();
        let mut results = Vec::new();
        let mut disconnected = false;
        loop {
            match monitor.try_recv() {
                Ok(result) => results.push(result),
                Err(std::sync::mpsc::TryRecvError::Empty) => break,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                    disconnected = true;
                    break;
                }
            }
        }

        for result in results {
            let _ = self.accept_process_scan_result(result, current_revision);
        }

        if disconnected {
            self.latest_running_game_ids = None;
            self.latest_process_scan_revision = None;
            self.last_evaluated_power_inputs = None;
            self.latest_process_error =
                Some("Game process monitor result channel disconnected.".to_owned());
        }
    }

    #[cfg(windows)]
    fn accept_process_scan_result(
        &mut self,
        result: ProcessScanResult,
        current_revision: u64,
    ) -> Option<PowerDecision> {
        if self.shutting_down {
            return None;
        }
        if self.expected_process_selection_revision != Some(result.selection_revision)
            || result.selection_revision != current_revision
        {
            return None;
        }

        match result.outcome {
            Ok(running_game_ids) => {
                self.latest_running_game_ids = Some(running_game_ids);
                self.latest_process_scan_revision = Some(result.selection_revision);
                self.latest_process_error = None;
                self.evaluate_power_decision()
            }
            Err(error) => {
                self.latest_running_game_ids = None;
                self.latest_process_scan_revision = None;
                self.last_evaluated_power_inputs = None;
                self.latest_process_error = Some(error.to_string());
                None
            }
        }
    }

    #[cfg(windows)]
    fn evaluate_power_decision(&mut self) -> Option<PowerDecision> {
        if self.shutting_down {
            return None;
        }
        let expected_revision = self.expected_process_selection_revision?;
        if self.latest_process_scan_revision != Some(expected_revision) {
            return None;
        }
        let (Some(ac_line_status), Some(running_game_ids)) =
            (self.ac_line_status, self.latest_running_game_ids.as_ref())
        else {
            return None;
        };

        let inputs = (ac_line_status, !running_game_ids.is_empty());
        if self.last_evaluated_power_inputs == Some(inputs) {
            return None;
        }

        match self
            .power_coordinator
            .update(ac_line_status, Some(running_game_ids.clone()))
        {
            Ok(Some(decision)) => {
                self.last_evaluated_power_inputs = Some(inputs);
                self.latest_power_error = None;
                self.apply_new_power_decision(decision, inputs, expected_revision, Instant::now());
                Some(decision)
            }
            Ok(None) => {
                self.last_evaluated_power_inputs = Some(inputs);
                if let (Some(pending), Some(selection_revision)) = (
                    self.pending_power_decision.as_mut(),
                    self.latest_process_scan_revision,
                ) && self.power_coordinator.latest_decision() == Some(pending.decision)
                {
                    pending.inputs = inputs;
                    pending.selection_revision = selection_revision;
                }
                None
            }
            Err(error) => {
                self.ac_line_status = None;
                self.last_evaluated_power_inputs = None;
                self.record_power_error(error.to_string());
                None
            }
        }
    }

    #[cfg(windows)]
    fn apply_new_power_decision(
        &mut self,
        decision: PowerDecision,
        inputs: (u8, bool),
        selection_revision: u64,
        now: Instant,
    ) {
        if self.shutting_down {
            return;
        }
        let report = self.power_application.apply_decision(decision, inputs.0);
        self.update_baseline_capture_errors();

        self.pending_power_decision = Some(PendingPowerDecision {
            decision,
            inputs,
            selection_revision,
        });
        self.power_retry_deadlines = PowerRetryDeadlines::default();
        self.schedule_all_failed_settings(&report, decision, inputs.0, now);
        self.latest_power_application_report = Some(report);
    }

    #[cfg(windows)]
    fn schedule_all_failed_settings(
        &mut self,
        report: &PowerApplicationReport,
        decision: PowerDecision,
        ac_line_status: u8,
        now: Instant,
    ) {
        self.power_retry_deadlines.active_power_plan =
            retry_deadline_for_error(report.errors.active_power_plan.as_ref(), true, now);

        match (ac_line_status, decision.mode) {
            (1, Some(_)) => {
                self.power_retry_deadlines.ac_power_mode =
                    retry_deadline_for_error(report.errors.ac_power_mode.as_ref(), false, now);
            }
            (0, Some(_)) => {
                self.power_retry_deadlines.dc_power_mode =
                    retry_deadline_for_error(report.errors.dc_power_mode.as_ref(), false, now);
            }
            _ => {}
        }
    }

    #[cfg(windows)]
    fn retry_failed_power_settings_if_due(
        &mut self,
        now: Instant,
        current_selection_revision: Option<u64>,
    ) -> bool {
        if self.shutting_down {
            return false;
        }
        let Some(pending) = self.current_pending_decision(current_selection_revision) else {
            return false;
        };
        let ac_line_status = pending.inputs.0;
        let mut selected_settings = PowerSettingFlags {
            active_power_plan: self
                .power_retry_deadlines
                .active_power_plan
                .is_some_and(|deadline| deadline <= now),
            ..Default::default()
        };
        match (ac_line_status, pending.decision.mode) {
            (1, Some(_)) => {
                selected_settings.ac_power_mode = self
                    .power_retry_deadlines
                    .ac_power_mode
                    .is_some_and(|deadline| deadline <= now);
            }
            (0, Some(_)) => {
                selected_settings.dc_power_mode = self
                    .power_retry_deadlines
                    .dc_power_mode
                    .is_some_and(|deadline| deadline <= now);
            }
            _ => {}
        }
        if !selected_settings.active_power_plan
            && !selected_settings.ac_power_mode
            && !selected_settings.dc_power_mode
        {
            return false;
        }

        let attempt_report = self.power_application.apply_selected_settings(
            pending.decision,
            ac_line_status,
            &selected_settings,
        );
        self.update_baseline_capture_errors();
        self.merge_retry_report(attempt_report, &selected_settings);
        self.schedule_selected_retries(&selected_settings, now);
        true
    }

    #[cfg(windows)]
    fn current_valid_power_decision(
        &self,
        current_selection_revision: Option<u64>,
    ) -> Option<PowerDecision> {
        if self.shutting_down
            || self.latest_power_error.is_some()
            || self.latest_process_error.is_some()
        {
            return None;
        }
        let ac_line_status = self.ac_line_status?;
        if !matches!(ac_line_status, 0 | 1) {
            return None;
        }

        let current_revision = current_selection_revision?;
        if self.expected_process_selection_revision != Some(current_revision)
            || self.latest_process_scan_revision != Some(current_revision)
        {
            return None;
        }
        let running_game_ids = self.latest_running_game_ids.as_ref()?;
        let latest_decision = self.power_coordinator.latest_decision()?;
        let decision = decide_power_actions(ac_line_status, !running_game_ids.is_empty()).ok()?;
        (latest_decision == decision).then_some(latest_decision)
    }

    #[cfg(windows)]
    fn current_pending_decision(
        &self,
        current_selection_revision: Option<u64>,
    ) -> Option<PendingPowerDecision> {
        if self.shutting_down {
            return None;
        }
        let pending = self.pending_power_decision?;
        let ac_line_status = self.ac_line_status?;
        if !matches!(ac_line_status, 0 | 1) {
            return None;
        }
        let running_game_ids = self.latest_running_game_ids.as_ref()?;
        let expected_revision = self.expected_process_selection_revision?;
        let current_revision = current_selection_revision?;
        if expected_revision != current_revision
            || self.latest_process_scan_revision != Some(current_revision)
            || pending.selection_revision != current_revision
            || pending.inputs != (ac_line_status, !running_game_ids.is_empty())
            || self.power_coordinator.latest_decision() != Some(pending.decision)
        {
            return None;
        }
        Some(pending)
    }

    #[cfg(windows)]
    fn retry_wake_after(
        &self,
        now: Instant,
        current_selection_revision: Option<u64>,
    ) -> Option<Duration> {
        let pending = self.current_pending_decision(current_selection_revision)?;
        let deadlines = &self.power_retry_deadlines;
        let mut earliest = deadlines.active_power_plan;
        let mode_deadline = match (pending.inputs.0, pending.decision.mode) {
            (1, Some(_)) => deadlines.ac_power_mode,
            (0, Some(_)) => deadlines.dc_power_mode,
            _ => None,
        };
        if let Some(deadline) = mode_deadline {
            earliest = Some(earliest.map_or(deadline, |current| current.min(deadline)));
        }
        earliest.map(|deadline| deadline.saturating_duration_since(now))
    }

    #[cfg(windows)]
    fn schedule_selected_retries(&mut self, selected_settings: &PowerSettingFlags, now: Instant) {
        let Some(report) = self.latest_power_application_report.as_ref() else {
            return;
        };
        if selected_settings.active_power_plan {
            self.power_retry_deadlines.active_power_plan =
                retry_deadline_for_error(report.errors.active_power_plan.as_ref(), true, now);
        }
        if selected_settings.ac_power_mode {
            self.power_retry_deadlines.ac_power_mode =
                retry_deadline_for_error(report.errors.ac_power_mode.as_ref(), false, now);
        }
        if selected_settings.dc_power_mode {
            self.power_retry_deadlines.dc_power_mode =
                retry_deadline_for_error(report.errors.dc_power_mode.as_ref(), false, now);
        }
    }

    #[cfg(windows)]
    fn merge_retry_report(
        &mut self,
        attempt: PowerApplicationReport,
        selected_settings: &PowerSettingFlags,
    ) {
        let Some(latest) = self.latest_power_application_report.as_mut() else {
            self.latest_power_application_report = Some(attempt);
            return;
        };
        if selected_settings.active_power_plan {
            latest.errors.active_power_plan = attempt.errors.active_power_plan;
            latest.ownership_relinquished.active_power_plan |=
                attempt.ownership_relinquished.active_power_plan;
        }
        if selected_settings.ac_power_mode {
            latest.errors.ac_power_mode = attempt.errors.ac_power_mode;
            latest.ownership_relinquished.ac_power_mode |=
                attempt.ownership_relinquished.ac_power_mode;
        }
        if selected_settings.dc_power_mode {
            latest.errors.dc_power_mode = attempt.errors.dc_power_mode;
            latest.ownership_relinquished.dc_power_mode |=
                attempt.ownership_relinquished.dc_power_mode;
        }
    }

    #[cfg(windows)]
    fn update_baseline_capture_errors(&mut self) {
        let captured = self.power_application.baseline_capture_status();
        if captured.active_power_plan {
            self.baseline_capture_errors.active_power_plan = None;
        }
        if captured.ac_power_mode {
            self.baseline_capture_errors.ac_power_mode = None;
        }
        if captured.dc_power_mode {
            self.baseline_capture_errors.dc_power_mode = None;
        }
    }

    #[cfg(windows)]
    fn shutdown(&mut self) {
        if !self.shutting_down {
            self.shutting_down = true;
            self.pending_power_decision = None;
            self.power_retry_deadlines = PowerRetryDeadlines::default();
        }

        let process_monitor = &mut self.process_monitor;
        let power_application = &mut self.power_application;
        let report = stop_monitor_then_restore(
            || {
                if let Some(monitor) = process_monitor {
                    monitor.shutdown();
                }
            },
            || power_application.restore(),
        );
        self.retain_power_restore_report(report);
    }

    #[cfg(windows)]
    fn retain_power_restore_report(&mut self, attempt: PowerRestoreReport) {
        let Some(latest) = self.latest_power_restore_report.as_mut() else {
            self.latest_power_restore_report = Some(attempt);
            return;
        };
        latest.errors.active_power_plan = attempt.errors.active_power_plan;
        latest.errors.ac_power_mode = attempt.errors.ac_power_mode;
        latest.errors.dc_power_mode = attempt.errors.dc_power_mode;
        latest.errors.mode_source = attempt.errors.mode_source;
        latest.skipped_external_changes.active_power_plan |=
            attempt.skipped_external_changes.active_power_plan;
        latest.skipped_external_changes.ac_power_mode |=
            attempt.skipped_external_changes.ac_power_mode;
        latest.skipped_external_changes.dc_power_mode |=
            attempt.skipped_external_changes.dc_power_mode;
    }

    #[cfg(windows)]
    fn refresh_ac_line_status_if_due(
        &mut self,
        now: Instant,
        read_status: impl FnOnce() -> io::Result<u8>,
    ) -> bool {
        if self.shutting_down {
            return false;
        }
        if !should_refresh_power_status(self.last_power_status_refresh, now) {
            return false;
        }

        self.last_power_status_refresh = Some(now);
        let previous_status = self.ac_line_status.take();

        match read_status() {
            Ok(status @ (0 | 1)) => {
                self.ac_line_status = Some(status);
                if previous_status != Some(status) {
                    self.last_evaluated_power_inputs = None;
                }
                self.latest_power_error = None;
            }
            Ok(status) => {
                self.last_evaluated_power_inputs = None;
                self.record_power_error(format!(
                    "GetSystemPowerStatus returned invalid AC line status {status}"
                ));
            }
            Err(error) => {
                self.last_evaluated_power_inputs = None;
                self.record_power_error(format!("GetSystemPowerStatus failed: {error}"));
            }
        }

        true
    }

    #[cfg(windows)]
    fn refresh_actual_power_settings_if_due(&mut self, now: Instant) -> bool {
        if self.shutting_down
            || !should_refresh_actual_power_settings(self.actual_power_settings.last_refresh, now)
        {
            return false;
        }

        self.actual_power_settings.last_refresh = Some(now);
        let active_power_plan = self.power_application.read_current_active_power_plan();
        let ac_power_mode = self.power_application.read_current_ac_power_mode();
        let dc_power_mode = self.power_application.read_current_dc_power_mode();

        self.actual_power_settings
            .active_power_plan
            .record(active_power_plan);
        self.actual_power_settings
            .ac_power_mode
            .record(ac_power_mode);
        self.actual_power_settings
            .dc_power_mode
            .record(dc_power_mode);
        true
    }

    #[cfg(windows)]
    fn record_power_error(&mut self, message: String) {
        if self.latest_power_error.as_deref() != Some(message.as_str()) {
            eprintln!("{message}");
        }
        self.latest_power_error = Some(message);
    }

    fn request_manual_game_add(&mut self, executable_path: std::path::PathBuf) {
        if let Some(launcher) = detect_known_launcher(&executable_path) {
            self.pending_launcher_confirmation = Some((executable_path, launcher));
        } else {
            self.add_manual_executable(&executable_path);
        }
    }

    fn add_manual_executable(&mut self, executable_path: &std::path::Path) {
        self.add_manual_executable_with(executable_path, |application, path| {
            application.add_manual_game(path)
        });
    }

    fn add_manual_executable_with(
        &mut self,
        executable_path: &std::path::Path,
        add: impl FnOnce(&mut GamePickerApplication, &std::path::Path) -> std::io::Result<bool>,
    ) {
        let game_name = executable_path
            .file_stem()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| "game".to_owned());
        match add(&mut self.game_picker_application, executable_path) {
            Ok(true) => {
                self.feedback = Some((
                    FeedbackKind::Added,
                    format!("Manual game {game_name} was added."),
                ));
            }
            Ok(false) => {
                self.feedback = Some((
                    FeedbackKind::Duplicate,
                    format!("{game_name} is already in the game library."),
                ));
            }
            Err(error) => {
                self.feedback = Some((
                    FeedbackKind::Error,
                    format!("Could not add {game_name}: {error}"),
                ));
            }
        }
    }

    fn confirm_launcher_add(
        &mut self,
        add: impl FnOnce(&mut GamePickerApplication, &std::path::Path) -> std::io::Result<bool>,
    ) {
        if let Some((executable_path, _)) = self.pending_launcher_confirmation.take() {
            self.add_manual_executable_with(&executable_path, add);
        }
    }

    fn cancel_launcher_add(&mut self) {
        self.pending_launcher_confirmation = None;
    }

    fn show_header(
        &self,
        ui: &mut eframe::egui::Ui,
        game_count: usize,
        selected_count: usize,
        xbox_candidate_count: usize,
    ) {
        use eframe::egui::{Color32, RichText};

        ui.horizontal_wrapped(|ui| {
            ui.vertical(|ui| {
                ui.heading(RichText::new("Power Mode Switcher").size(25.0));
                ui.label("Choose which games use Ultimate Performance.");
            });
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("GAMES").small().weak());
                    ui.label(RichText::new(game_count.to_string()).strong().size(18.0));
                });
            });
            ui.group(|ui| {
                ui.horizontal(|ui| {
                    ui.label(RichText::new("SELECTED").small().weak());
                    ui.label(
                        RichText::new(selected_count.to_string())
                            .strong()
                            .size(18.0),
                    );
                });
            });
        });
        ui.add_space(8.0);

        #[cfg(windows)]
        self.show_status_dashboard(ui, selected_count);

        if let Some((kind, message)) = &self.feedback {
            let color = if kind.is_error() {
                ui.visuals().error_fg_color
            } else {
                Color32::from_rgb(125, 190, 145)
            };
            ui.group(|ui| {
                ui.colored_label(
                    color,
                    RichText::new(format!("{}: {message}", kind.label())).strong(),
                );
            });
            ui.add_space(6.0);
        }

        let candidate_summary = if xbox_candidate_count == 1 {
            "1 Xbox candidate discovered".to_owned()
        } else {
            format!("{xbox_candidate_count} Xbox candidates discovered")
        };
        ui.label(RichText::new(candidate_summary).small().weak());
        ui.add_space(4.0);
    }

    fn show_game_library(
        &mut self,
        ui: &mut eframe::egui::Ui,
        games: &[crate::game_picker::GamePickerItem],
        list_height: Option<f32>,
    ) {
        use eframe::egui::{Button, RichText, ScrollArea};

        eframe::egui::Frame::group(ui.style())
            .inner_margin(eframe::egui::Margin {
                left: 4,
                right: 8,
                top: 8,
                bottom: 8,
            })
            .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Game Library");
                ui.label(RichText::new(format!("{} games", games.len())).weak());
            });
            ui.add_space(4.0);
            if ui
                .add_sized(
                    [ui.available_width(), 32.0],
                    Button::new("Add Game").fill(eframe::egui::Color32::from_rgb(55, 88, 125)),
                )
                .clicked()
                && let Some(executable_path) = rfd::FileDialog::new()
                    .add_filter("Windows executable", &["exe"])
                    .pick_file()
            {
                self.request_manual_game_add(executable_path);
                ui.ctx().request_repaint();
            }

            if games.is_empty() {
                show_empty_state(
                    ui,
                    "Your library is empty",
                    "Add an executable or wait for Steam and Epic discovery.",
                );
            } else {
                let mut show_games = |ui: &mut eframe::egui::Ui| {
                    for game in games {
                        ui.push_id(&game.id, |ui| {
                            ui.group(|ui| {
                                ui.set_width(ui.available_width());
                                ui.label(RichText::new(&game.name).strong().size(16.0));
                                ui.horizontal_wrapped(|ui| {
                                    ui.label(RichText::new(source_label(&game.source)).small().weak());
                                    let mut selected = self
                                        .game_picker_application
                                        .is_game_selected(&game.id);
                                    if ui.checkbox(&mut selected, "Ultimate Performance").changed() {
                                        match self
                                            .game_picker_application
                                            .set_game_selected(&game.id, selected)
                                        {
                                            Ok(true) => {
                                                #[cfg(windows)]
                                                self.update_process_monitor_selection();
                                                self.feedback = Some((
                                                    FeedbackKind::SelectionChanged,
                                                    if selected {
                                                        format!("{} selected.", game.name)
                                                    } else {
                                                        format!("{} deselected.", game.name)
                                                    },
                                                ));
                                                ui.ctx().request_repaint();
                                            }
                                            Ok(false) => {}
                                            Err(error) => {
                                                self.feedback = Some((
                                                    FeedbackKind::Error,
                                                    format!(
                                                        "Could not save selection for {}: {error}",
                                                        game.name
                                                    ),
                                                ));
                                                ui.ctx().request_repaint();
                                            }
                                        }
                                    }

                                    if ui.small_button("Remove").clicked() {
                                        match self.game_picker_application.remove_game(&game.id) {
                                            Ok(true) => {
                                                #[cfg(windows)]
                                                self.update_process_monitor_selection();
                                                self.feedback = Some((
                                                    FeedbackKind::Removed,
                                                    format!("{} removed from the library.", game.name),
                                                ));
                                                ui.ctx().request_repaint();
                                            }
                                            Ok(false) => {
                                                self.feedback = Some((
                                                    FeedbackKind::Error,
                                                    format!("{} was not in the library.", game.name),
                                                ));
                                                ui.ctx().request_repaint();
                                            }
                                            Err(error) => {
                                                self.feedback = Some((
                                                    FeedbackKind::Error,
                                                    format!("Could not remove {}: {error}", game.name),
                                                ));
                                                ui.ctx().request_repaint();
                                            }
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                                show_path_label(ui, "Installation directory", &game.installation_dir);
                            });
                        });
                        ui.add_space(5.0);
                    }
                };
                if let Some(list_height) = list_height {
                    ScrollArea::vertical()
                        .id_salt("game-library-list")
                        .max_height(list_height)
                        .show(ui, |ui| show_games(ui));
                } else {
                    show_games(ui);
                }
            }
        });
    }

    fn show_xbox_candidates(
        &mut self,
        ui: &mut eframe::egui::Ui,
        games: &[crate::game_picker::GamePickerItem],
        list_height: Option<f32>,
    ) {
        use eframe::egui::{Button, RichText, ScrollArea, TextEdit};

        let xbox_candidates = self.game_picker_application.xbox_candidates().to_vec();
        ui.group(|ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("Xbox / Microsoft Store Candidates");
                ui.label(RichText::new(format!("{} candidates", xbox_candidates.len())).weak());
            });

            if xbox_candidates.is_empty() {
                show_empty_state(
                    ui,
                    "No candidates discovered",
                    "Microsoft Store apps are shown here only when discovery finds a valid candidate.",
                );
                return;
            }

            ui.add_space(4.0);
            ui.add(
                TextEdit::singleline(&mut self.xbox_search)
                    .hint_text("Search display or package name")
                    .desired_width(ui.available_width()),
            );

            let available_candidates: Vec<_> = xbox_candidates
                .iter()
                .filter(|candidate| !games.iter().any(|game| game.id == candidate.id))
                .filter(|candidate| candidate_matches_search(candidate, &self.xbox_search))
                .collect();
            if available_candidates.is_empty() {
                let has_unadded_candidates = xbox_candidates
                    .iter()
                    .any(|candidate| !games.iter().any(|game| game.id == candidate.id));
                if has_unadded_candidates {
                    show_empty_state(
                        ui,
                        "No matches",
                        "Try a different display name or package name.",
                    );
                } else {
                    show_empty_state(
                        ui,
                        "All candidates are in the library",
                        "New candidates remain separate until you explicitly add them.",
                    );
                }
                return;
            }

            let show_candidates = |ui: &mut eframe::egui::Ui| {
                    for candidate in available_candidates {
                        ui.push_id(&candidate.id, |ui| {
                            ui.group(|ui| {
                                ui.label(RichText::new(&candidate.name).strong().size(16.0));
                                ui.label(
                                    RichText::new("Candidate - not in library")
                                        .small()
                                        .weak(),
                                );
                                show_path_label(
                                    ui,
                                    "Installation directory",
                                    &candidate.installation_dir,
                                );
                                ui.add_space(4.0);
                                if ui
                                    .add_sized(
                                        [ui.available_width(), 30.0],
                                        Button::new("Add to Game Library").fill(
                                            eframe::egui::Color32::from_rgb(55, 88, 125),
                                        ),
                                    )
                                    .clicked()
                                {
                                    match self
                                        .game_picker_application
                                        .add_xbox_candidate(&candidate.id)
                                    {
                                        Ok(true) => {
                                            self.feedback = Some((
                                                FeedbackKind::Added,
                                                format!(
                                                    "{} added to the game library.",
                                                    candidate.name
                                                ),
                                            ));
                                            ui.ctx().request_repaint();
                                        }
                                        Ok(false) => {
                                            self.feedback = Some((
                                                FeedbackKind::Duplicate,
                                                format!(
                                                    "{} is already in the game library.",
                                                    candidate.name
                                                ),
                                            ));
                                            ui.ctx().request_repaint();
                                        }
                                        Err(error) => {
                                            self.feedback = Some((
                                                FeedbackKind::Error,
                                                format!(
                                                    "Could not add {}: {error}",
                                                    candidate.name
                                                ),
                                            ));
                                        }
                                    }
                                }
                            });
                        });
                        ui.add_space(5.0);
                    }
                };
            if let Some(list_height) = list_height {
                ScrollArea::vertical()
                    .id_salt("xbox-candidate-list")
                    .max_height(list_height)
                    .show(ui, show_candidates);
            } else {
                show_candidates(ui);
            }
        });
    }

    fn show_launcher_confirmation(&mut self, ui: &mut eframe::egui::Ui) {
        use eframe::egui::{Align2, Button, Color32, RichText, ScrollArea, Vec2, Window};

        if let Some((executable_path, launcher)) = self.pending_launcher_confirmation.clone() {
            let mut add_anyway = false;
            let mut cancel = false;
            Window::new("Game launcher detected")
                .collapsible(false)
                .resizable(false)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ui.ctx(), |ui| {
                    ui.set_min_width(360.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new(format!("{} may be a game launcher", launcher.display_name()))
                                .strong()
                                .size(18.0)
                                .color(Color32::from_rgb(235, 190, 105)),
                        );
                    });
                    ui.add_space(8.0);
                    ui.label(
                        "This appears to be a launcher rather than the actual game. Adding it may not allow the game to be detected while running.",
                    );
                    ui.add_space(8.0);
                    ui.label(RichText::new("Selected executable").strong());
                    ScrollArea::horizontal()
                        .max_height(42.0)
                        .show(ui, |ui| show_path_label(ui, "Path", &executable_path));
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        add_anyway = ui
                            .add(
                                Button::new("Add Anyway")
                                    .fill(Color32::from_rgb(55, 88, 125)),
                            )
                            .clicked();
                        cancel = ui.button("Cancel").clicked();
                    });
                });
            if add_anyway {
                self.confirm_launcher_add(|application, path| application.add_manual_game(path));
            } else if cancel {
                self.cancel_launcher_add();
            }
        }
    }
}

impl eframe::App for PowerModeSwitcherApp {
    #[cfg(windows)]
    fn logic(&mut self, ctx: &eframe::egui::Context, _frame: &mut eframe::Frame) {
        if self.shutting_down {
            return;
        }
        let now = Instant::now();
        self.refresh_ac_line_status_if_due(now, || {
            get_system_power_status().map(|status| status.ACLineStatus)
        });
        self.refresh_actual_power_settings_if_due(now);
        self.poll_process_monitor();
        let _ = self.evaluate_power_decision();

        let now = Instant::now();
        let current_revision = self
            .process_monitor
            .as_ref()
            .map(GameProcessMonitor::selection_revision);
        self.retry_failed_power_settings_if_due(now, current_revision);

        let next_refresh =
            time_until_next_power_status_refresh(self.last_power_status_refresh, now);
        let next_actual_refresh = time_until_next_actual_power_settings_refresh(
            self.actual_power_settings.last_refresh,
            now,
        );
        let next_refresh = next_refresh.min(next_actual_refresh);
        let next_retry = self.retry_wake_after(now, current_revision);
        ctx.request_repaint_after(next_retry.map_or(next_refresh, |retry| retry.min(next_refresh)));
    }

    fn ui(&mut self, ui: &mut eframe::egui::Ui, _frame: &mut eframe::Frame) {
        use eframe::egui::{Frame, ScrollArea};

        eframe::egui::CentralPanel::default().show(ui, |ui| {
            let games = self.game_picker_application.games();
            let xbox_candidate_count = self.game_picker_application.xbox_candidates().len();
            let selected_count = self.game_picker_application.selected_games().len();
            Frame::new()
                .fill(ui.visuals().window_fill())
                .inner_margin(12)
                .outer_margin(4)
                .corner_radius(6)
                .show(ui, |ui| {
                    if ui.available_width() >= TWO_COLUMN_MIN_WIDTH {
                        self.show_header(ui, games.len(), selected_count, xbox_candidate_count);
                        let list_height = (ui.available_height() - 96.0).clamp(120.0, 600.0);
                        let column_height = ui.available_height();
                        ui.horizontal_top(|ui| {
                            let column_gap = (ui.available_width() * 0.02)
                                .clamp(WIDE_COLUMN_GAP_MIN, WIDE_COLUMN_GAP_MAX);
                            let available_width = ui.available_width();
                            let item_spacing = ui.spacing().item_spacing.x;
                            let column_width = (available_width - column_gap) * 0.5;
                            let extra_gap = (column_gap - item_spacing).max(0.0);

                            ui.allocate_ui_with_layout(
                                eframe::egui::vec2(column_width, column_height),
                                eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                                |column| {
                                    self.show_game_library(column, &games, Some(list_height));
                                },
                            );
                            ui.add_space(extra_gap);
                            ui.allocate_ui_with_layout(
                                eframe::egui::vec2(column_width, column_height),
                                eframe::egui::Layout::top_down(eframe::egui::Align::Min),
                                |column| {
                                    self.show_xbox_candidates(column, &games, Some(list_height));
                                },
                            );
                        });
                    } else {
                        ScrollArea::vertical()
                            .id_salt("application-content")
                            .show(ui, |ui| {
                                self.show_header(
                                    ui,
                                    games.len(),
                                    selected_count,
                                    xbox_candidate_count,
                                );
                                self.show_game_library(ui, &games, None);
                                ui.add_space(8.0);
                                self.show_xbox_candidates(ui, &games, None);
                            });
                    }

                    self.show_launcher_confirmation(ui);
                });
        });
    }

    #[cfg(windows)]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.shutdown();
    }
}

#[cfg(windows)]
impl Drop for PowerModeSwitcherApp {
    fn drop(&mut self) {
        if std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| self.shutdown())).is_err() {
            use std::io::Write;

            let mut stderr = std::io::stderr().lock();
            let _ = stderr.write_all(b"Power settings shutdown failed during Drop.\n");
        }

        if let Some(report) = &self.latest_power_restore_report {
            use std::io::Write;

            let mut stderr = std::io::stderr().lock();
            for (setting, error) in [
                (
                    "active power plan",
                    report.errors.active_power_plan.as_ref(),
                ),
                ("AC power mode", report.errors.ac_power_mode.as_ref()),
                ("DC power mode", report.errors.dc_power_mode.as_ref()),
            ] {
                if let Some(error) = error {
                    let _ = writeln!(stderr, "Could not restore {setting}: {error}");
                }
            }
        }
    }
}

#[cfg(windows)]
fn stop_monitor_then_restore(
    stop_monitor: impl FnOnce(),
    restore: impl FnOnce() -> PowerRestoreReport,
) -> PowerRestoreReport {
    stop_monitor();
    restore()
}

#[cfg(windows)]
fn should_refresh_power_status(last_refresh: Option<Instant>, now: Instant) -> bool {
    last_refresh.is_none_or(|last_refresh| {
        now.saturating_duration_since(last_refresh) >= POWER_STATUS_REFRESH_INTERVAL
    })
}

#[cfg(windows)]
fn should_refresh_actual_power_settings(last_refresh: Option<Instant>, now: Instant) -> bool {
    last_refresh.is_none_or(|last_refresh| {
        now.saturating_duration_since(last_refresh) >= ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL
    })
}

#[cfg(windows)]
fn time_until_next_power_status_refresh(last_refresh: Option<Instant>, now: Instant) -> Duration {
    last_refresh.map_or(Duration::ZERO, |last_refresh| {
        POWER_STATUS_REFRESH_INTERVAL.saturating_sub(now.saturating_duration_since(last_refresh))
    })
}

#[cfg(windows)]
fn time_until_next_actual_power_settings_refresh(
    last_refresh: Option<Instant>,
    now: Instant,
) -> Duration {
    last_refresh.map_or(Duration::ZERO, |last_refresh| {
        ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL
            .saturating_sub(now.saturating_duration_since(last_refresh))
    })
}

#[cfg(windows)]
fn retry_deadline_for_error(
    error: Option<&io::Error>,
    is_active_power_plan: bool,
    now: Instant,
) -> Option<Instant> {
    let error = error?;
    let interval = if is_active_power_plan && error.kind() == io::ErrorKind::NotFound {
        UNAVAILABLE_POWER_PLAN_RECHECK_INTERVAL
    } else {
        POWER_APPLICATION_RETRY_INTERVAL
    };
    Some(now + interval)
}

fn show_path_label(ui: &mut eframe::egui::Ui, label: &str, path: &std::path::Path) {
    let path_text = path.display().to_string();
    let response = ui.add(
        eframe::egui::Label::new(format!("{label}: {path_text}"))
            .wrap_mode(eframe::egui::TextWrapMode::Truncate),
    );
    response.on_hover_text(path_text);
}

fn show_empty_state(ui: &mut eframe::egui::Ui, heading: &str, message: &str) {
    ui.add_space(8.0);
    ui.vertical_centered(|ui| {
        ui.label(eframe::egui::RichText::new(heading).strong());
        ui.label(eframe::egui::RichText::new(message).weak());
    });
    ui.add_space(8.0);
}

fn candidate_matches_search(candidate: &crate::game_library::GameEntry, query: &str) -> bool {
    let query = query.trim();
    if query.is_empty() {
        return true;
    }

    let package_name = match &candidate.id {
        crate::game_library::GameId::XboxPackageFamilyName(package_family_name) => {
            package_family_name.split_once('_').map(|(name, _)| name)
        }
        _ => None,
    };

    candidate
        .name
        .to_lowercase()
        .contains(&query.to_lowercase())
        || package_name.is_some_and(|name| name.to_lowercase().contains(&query.to_lowercase()))
}

fn source_label(source: &crate::game_library::GameSource) -> &'static str {
    match source {
        crate::game_library::GameSource::Steam => "Steam",
        crate::game_library::GameSource::Epic => "Epic",
        crate::game_library::GameSource::Xbox => "Xbox",
        crate::game_library::GameSource::Manual => "Manual",
    }
}

#[cfg(windows)]
fn application_errors_present(errors: &PowerApplicationErrors) -> bool {
    errors.active_power_plan.is_some()
        || errors.ac_power_mode.is_some()
        || errors.dc_power_mode.is_some()
        || errors.mode_source.is_some()
}

#[cfg(windows)]
fn collect_dashboard_diagnostics(
    power_status_error: Option<&str>,
    process_error: Option<&str>,
    baseline_errors: &PowerApplicationErrors,
    application_report: Option<&PowerApplicationReport>,
    actual_settings: &ActualPowerSettingsReadings,
) -> Vec<DashboardDiagnostic> {
    let mut diagnostics = Vec::new();
    push_dashboard_diagnostic(
        &mut diagnostics,
        "Power status",
        power_status_error.map(str::to_owned),
    );
    push_dashboard_diagnostic(
        &mut diagnostics,
        "Game process monitor",
        process_error.map(str::to_owned),
    );
    push_power_application_errors(&mut diagnostics, baseline_errors, true);
    if let Some(report) = application_report {
        push_power_application_errors(&mut diagnostics, &report.errors, false);
    }
    if let Some(error) = &actual_settings.active_power_plan.latest_error {
        push_dashboard_diagnostic(
            &mut diagnostics,
            "Actual active power plan read",
            Some(error.clone()),
        );
    }
    if let Some(error) = &actual_settings.ac_power_mode.latest_error {
        push_dashboard_diagnostic(
            &mut diagnostics,
            "Actual AC power mode read",
            Some(error.clone()),
        );
    }
    if let Some(error) = &actual_settings.dc_power_mode.latest_error {
        push_dashboard_diagnostic(
            &mut diagnostics,
            "Actual DC power mode read",
            Some(error.clone()),
        );
    }
    diagnostics
}

#[cfg(windows)]
fn push_power_application_errors(
    diagnostics: &mut Vec<DashboardDiagnostic>,
    errors: &PowerApplicationErrors,
    is_baseline: bool,
) {
    let (plan_source, ac_mode_source, dc_mode_source) = if is_baseline {
        (
            "Baseline capture: active power plan",
            "Baseline capture: AC power mode",
            "Baseline capture: DC power mode",
        )
    } else {
        (
            "Power-setting application: active power plan",
            "Power-setting application: AC power mode",
            "Power-setting application: DC power mode",
        )
    };
    push_io_diagnostic(diagnostics, plan_source, errors.active_power_plan.as_ref());
    push_io_diagnostic(diagnostics, ac_mode_source, errors.ac_power_mode.as_ref());
    push_io_diagnostic(diagnostics, dc_mode_source, errors.dc_power_mode.as_ref());
    push_io_diagnostic(
        diagnostics,
        "Power source selection",
        errors.mode_source.as_ref(),
    );
}

#[cfg(windows)]
fn push_io_diagnostic(
    diagnostics: &mut Vec<DashboardDiagnostic>,
    source: &'static str,
    error: Option<&io::Error>,
) {
    push_dashboard_diagnostic(diagnostics, source, error.map(ToString::to_string));
}

#[cfg(windows)]
fn push_dashboard_diagnostic(
    diagnostics: &mut Vec<DashboardDiagnostic>,
    source: &'static str,
    message: Option<String>,
) {
    if let Some(message) = message {
        diagnostics.push(DashboardDiagnostic { source, message });
    }
}

#[cfg(windows)]
fn pending_power_retries(
    deadlines: &PowerRetryDeadlines,
    pending: Option<PendingPowerDecision>,
    now: Instant,
) -> Vec<PendingPowerRetry> {
    let Some(pending) = pending else {
        return Vec::new();
    };
    let mut retries = Vec::new();
    if let Some(deadline) = deadlines.active_power_plan {
        retries.push(PendingPowerRetry {
            setting: "Active power plan",
            remaining: deadline.saturating_duration_since(now),
        });
    }
    let mode_deadline = match (pending.inputs.0, pending.decision.mode) {
        (1, Some(_)) => deadlines
            .ac_power_mode
            .map(|deadline| ("AC power mode", deadline.saturating_duration_since(now))),
        (0, Some(_)) => deadlines
            .dc_power_mode
            .map(|deadline| ("DC power mode", deadline.saturating_duration_since(now))),
        _ => None,
    };
    if let Some((setting, remaining)) = mode_deadline {
        retries.push(PendingPowerRetry { setting, remaining });
    }
    retries
}

#[cfg(windows)]
fn retry_wait_description(remaining: Duration) -> String {
    if remaining.is_zero() {
        return "due now".to_owned();
    }
    let seconds = remaining
        .as_secs()
        .saturating_add(u64::from(remaining.subsec_nanos() > 0));
    format!("in about {seconds} seconds")
}

#[cfg(windows)]
fn desired_power_settings_summary(
    decision: Option<PowerDecision>,
    power_status_available: bool,
    power_status_failed: bool,
    process_status: ProcessScanStatus,
) -> String {
    let Some(decision) = decision else {
        if !power_status_available {
            return if power_status_failed {
                "Unavailable: power status could not be read".to_owned()
            } else {
                "Waiting for power status".to_owned()
            };
        }
        return match process_status {
            ProcessScanStatus::Failed => "Unavailable: game scan failed".to_owned(),
            ProcessScanStatus::Unavailable => "Unavailable: process monitor".to_owned(),
            ProcessScanStatus::Pending => "Waiting for current game scan".to_owned(),
            ProcessScanStatus::Complete { .. } => "No valid decision available".to_owned(),
        };
    };

    let plan = match decision.plan {
        crate::power_management::PowerPlan::Balanced => "Balanced plan",
        crate::power_management::PowerPlan::UltimatePerformance => "Ultimate Performance plan",
    };
    match decision.mode {
        Some(crate::power_management::PowerMode::BestPowerEfficiency) => {
            format!("{plan} - Best power efficiency mode")
        }
        Some(crate::power_management::PowerMode::Balanced) => {
            format!("{plan} - Balanced mode")
        }
        Some(crate::power_management::PowerMode::BestPerformance) => {
            format!("{plan} - Best performance mode")
        }
        None => format!("{plan} - Configured mode unchanged"),
    }
}

pub fn run(game_picker_application: GamePickerApplication) -> eframe::Result<()> {
    let native_options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([720.0, 480.0])
            .with_title("Power Mode Switcher"),
        ..Default::default()
    };

    eframe::run_native(
        "Power Mode Switcher",
        native_options,
        Box::new(move |creation_context| {
            Ok(Box::new(PowerModeSwitcherApp::new(
                game_picker_application,
                creation_context,
            )?))
        }),
    )
}

#[cfg(test)]
mod tests {
    #[cfg(windows)]
    use std::cell::RefCell;
    use std::fs;
    #[cfg(windows)]
    use std::io;
    use std::path::PathBuf;
    #[cfg(windows)]
    use std::rc::Rc;
    use std::sync::atomic::{AtomicU64, Ordering};
    #[cfg(windows)]
    use std::time::{Duration, Instant};

    #[cfg(windows)]
    use windows_sys::core::GUID;

    use crate::game_application::{GamePickerApplication, add_manual_game_with_save};
    use crate::game_library::{GameEntry, GameId, GameSource};
    use crate::game_manager::GameManagerReport;
    use crate::game_picker::GamePicker;
    #[cfg(windows)]
    use crate::game_process_monitor::ProcessScanResult;
    #[cfg(windows)]
    use crate::power_application::{PowerApplicationReport, PowerSettingsBackend};
    #[cfg(windows)]
    use crate::power_management::{PowerDecision, PowerMode, PowerPlan};

    #[cfg(windows)]
    use super::{
        ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL, POWER_APPLICATION_RETRY_INTERVAL,
        POWER_STATUS_REFRESH_INTERVAL, UNAVAILABLE_POWER_PLAN_RECHECK_INTERVAL,
    };
    use super::{
        ComparisonTarget, DashboardDiagnostic, FeedbackKind, PendingPowerDecision,
        PowerModeSwitcherApp, PowerRestoreReport, PowerRetryDeadlines, PowerSettingComparison,
        ProcessScanStatus, SettingReadState, candidate_matches_search, compare_actual_setting,
        configured_mode_target, derive_process_scan_status, pending_power_retries,
        retry_wait_description, stop_monitor_then_restore,
    };

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    #[cfg(windows)]
    const MOCK_POWER_VALUES: [GUID; 3] = [
        GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f001),
        GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f002),
        GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f003),
    ];

    #[cfg(windows)]
    #[derive(Default)]
    struct MockPowerSettingsState {
        read_failures_remaining: [usize; 3],
        setter_failures: [bool; 3],
        unavailable_power_plan: bool,
        values: [GUID; 3],
        read_counts: [usize; 3],
        setter_counts: [usize; 3],
    }

    #[cfg(windows)]
    pub(super) struct MockPowerSettingsBackend(Rc<RefCell<MockPowerSettingsState>>);

    #[cfg(windows)]
    impl MockPowerSettingsBackend {
        fn new(
            read_failures_remaining: [usize; 3],
            setter_failures: [bool; 3],
        ) -> (Self, Rc<RefCell<MockPowerSettingsState>>) {
            let state = Rc::new(RefCell::new(MockPowerSettingsState {
                read_failures_remaining,
                setter_failures,
                values: MOCK_POWER_VALUES,
                ..MockPowerSettingsState::default()
            }));
            (Self(state.clone()), state)
        }

        fn read(&mut self, index: usize) -> io::Result<GUID> {
            let mut state = self.0.borrow_mut();
            state.read_counts[index] += 1;
            if state.read_failures_remaining[index] > 0 {
                state.read_failures_remaining[index] -= 1;
                return Err(io::Error::other(format!(
                    "baseline read failed for {index}"
                )));
            }
            Ok(state.values[index])
        }

        fn set(&mut self, index: usize, value: &GUID) -> io::Result<()> {
            let mut state = self.0.borrow_mut();
            state.setter_counts[index] += 1;
            if index == 0 && state.unavailable_power_plan {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "power plan is unavailable",
                ));
            }
            if state.setter_failures[index] {
                return Err(io::Error::other(format!("setter failed for {index}")));
            }
            state.values[index] = *value;
            Ok(())
        }
    }

    #[cfg(windows)]
    impl Default for MockPowerSettingsBackend {
        fn default() -> Self {
            Self::new([0; 3], [false; 3]).0
        }
    }

    #[cfg(windows)]
    impl PowerSettingsBackend for MockPowerSettingsBackend {
        fn read_active_power_plan(&mut self) -> io::Result<GUID> {
            self.read(0)
        }

        fn read_ac_power_mode(&mut self) -> io::Result<GUID> {
            self.read(1)
        }

        fn read_dc_power_mode(&mut self) -> io::Result<GUID> {
            self.read(2)
        }

        fn set_active_power_plan(&mut self, value: &GUID) -> io::Result<()> {
            self.set(0, value)
        }

        fn set_ac_power_mode(&mut self, value: &GUID) -> io::Result<()> {
            self.set(1, value)
        }

        fn set_dc_power_mode(&mut self, value: &GUID) -> io::Result<()> {
            self.set(2, value)
        }
    }

    #[cfg(windows)]
    fn app_with_mock_backend(
        read_failures_remaining: [usize; 3],
        setter_failures: [bool; 3],
    ) -> (PowerModeSwitcherApp, Rc<RefCell<MockPowerSettingsState>>) {
        let (backend, state) =
            MockPowerSettingsBackend::new(read_failures_remaining, setter_failures);
        let app = PowerModeSwitcherApp::from_application_with_backend(
            GamePickerApplication {
                picker: GamePicker::default(),
                discovery_report: GameManagerReport::default(),
            },
            backend,
        );
        (app, state)
    }

    #[cfg(windows)]
    fn app_with_successfully_applied_decision() -> (PowerModeSwitcherApp, PowerDecision) {
        let (mut app, _) = app_with_mock_backend([0; 3], [false; 3]);
        let now = Instant::now();
        let running_game_ids = Vec::new();
        let decision = app
            .power_coordinator
            .update(1, Some(running_game_ids.clone()))
            .unwrap()
            .unwrap();
        app.ac_line_status = Some(1);
        app.last_power_status_refresh = Some(now);
        app.latest_running_game_ids = Some(running_game_ids);
        app.expected_process_selection_revision = Some(4);
        app.latest_process_scan_revision = Some(4);
        app.apply_new_power_decision(decision, (1, false), 4, now);
        app.pending_power_decision = None;

        assert!(
            app.latest_power_application_report
                .as_ref()
                .is_some_and(|report| !super::application_errors_present(&report.errors))
        );
        (app, decision)
    }

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "power-mode-switcher-launcher-confirmation-test-{}-{fixture_id}",
                std::process::id()
            ));
            fs::create_dir_all(&path).unwrap();
            Self { path }
        }
    }

    impl Drop for TestDirectory {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.path);
        }
    }

    fn app() -> PowerModeSwitcherApp {
        PowerModeSwitcherApp::from_application(GamePickerApplication {
            picker: GamePicker::default(),
            discovery_report: GameManagerReport::default(),
        })
    }

    #[cfg(windows)]
    #[test]
    fn initialization_retains_independent_baseline_errors_without_setting_values() {
        let (app, state) = app_with_mock_backend([1, 0, 1], [false; 3]);

        assert!(app.baseline_capture_errors.active_power_plan.is_some());
        assert!(app.baseline_capture_errors.ac_power_mode.is_none());
        assert!(app.baseline_capture_errors.dc_power_mode.is_some());
        assert_eq!(app.latest_power_error, None);
        assert_eq!(app.latest_process_error, None);
        assert_eq!(state.borrow().read_counts, [1, 1, 1]);
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
        assert!(app.latest_power_application_report.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn dashboard_diagnostics_identify_independent_sources_and_setting_errors() {
        let (mut app, _) = app_with_mock_backend([0; 3], [false; 3]);
        app.latest_power_error = Some("GetSystemPowerStatus failed: access denied".to_owned());
        app.latest_process_error = Some("process snapshot failed".to_owned());
        app.baseline_capture_errors.active_power_plan =
            Some(io::Error::other("baseline read failed"));

        let mut report = PowerApplicationReport::default();
        report.errors.active_power_plan = Some(io::Error::other("plan setter failed"));
        report.errors.ac_power_mode = Some(io::Error::other("AC mode setter failed"));
        report.errors.mode_source = Some(io::Error::other("invalid power source"));
        app.latest_power_application_report = Some(report);
        app.actual_power_settings.ac_power_mode.latest_error =
            Some("configured mode query failed".to_owned());

        assert_eq!(
            app.dashboard_diagnostics(),
            vec![
                DashboardDiagnostic {
                    source: "Power status",
                    message: "GetSystemPowerStatus failed: access denied".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Game process monitor",
                    message: "process snapshot failed".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Baseline capture: active power plan",
                    message: "baseline read failed".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Power-setting application: active power plan",
                    message: "plan setter failed".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Power-setting application: AC power mode",
                    message: "AC mode setter failed".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Power source selection",
                    message: "invalid power source".to_owned(),
                },
                DashboardDiagnostic {
                    source: "Actual AC power mode read",
                    message: "configured mode query failed".to_owned(),
                },
            ]
        );
    }

    #[cfg(windows)]
    #[test]
    fn recovered_actual_read_error_is_removed_from_dashboard_diagnostics() {
        let (mut app, _) = app_with_mock_backend([0; 3], [false; 3]);
        app.actual_power_settings
            .active_power_plan
            .record(Err(io::Error::other("temporary read failure")));

        let diagnostics = app.dashboard_diagnostics();
        assert_eq!(diagnostics.len(), 1);
        assert_eq!(diagnostics[0].source, "Actual active power plan read");
        assert_eq!(diagnostics[0].message, "temporary read failure");

        app.actual_power_settings
            .active_power_plan
            .record(Ok(MOCK_POWER_VALUES[0]));
        assert!(app.dashboard_diagnostics().is_empty());
        assert_eq!(
            app.actual_power_settings
                .active_power_plan
                .display(crate::power_management::describe_power_plan_guid),
            crate::power_management::describe_power_plan_guid(&MOCK_POWER_VALUES[0])
        );
    }

    #[cfg(windows)]
    #[test]
    fn pending_power_retries_report_each_setting_and_approximate_wait() {
        let now = Instant::now();
        let deadlines = PowerRetryDeadlines {
            active_power_plan: Some(now + Duration::from_millis(4_100)),
            ac_power_mode: Some(now + Duration::from_secs(12)),
            dc_power_mode: Some(now + Duration::from_secs(30)),
        };
        let pending = PendingPowerDecision {
            decision: PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            },
            inputs: (1, false),
            selection_revision: 0,
        };

        assert_eq!(
            pending_power_retries(&deadlines, Some(pending), now),
            vec![
                super::PendingPowerRetry {
                    setting: "Active power plan",
                    remaining: Duration::from_millis(4_100),
                },
                super::PendingPowerRetry {
                    setting: "AC power mode",
                    remaining: Duration::from_secs(12),
                },
            ]
        );
        assert_eq!(
            retry_wait_description(Duration::from_millis(4_100)),
            "in about 5 seconds"
        );
        assert_eq!(retry_wait_description(Duration::ZERO), "due now");
        assert!(pending_power_retries(&deadlines, None, now).is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn desired_and_actual_power_plan_values_are_compared_by_guid() {
        let desired = crate::power_management::power_plan_guid(PowerPlan::Balanced);
        let mut actual = SettingReadState::default();
        actual.record(Ok(desired));
        assert_eq!(
            compare_actual_setting(&actual, ComparisonTarget::Desired(desired)),
            PowerSettingComparison::Matches
        );
        assert_eq!(
            compare_actual_setting(&actual, ComparisonTarget::NoCurrentDecision),
            PowerSettingComparison::NoCurrentDecision
        );

        let other_plan = crate::power_management::power_plan_guid(PowerPlan::UltimatePerformance);
        actual.record(Ok(other_plan));
        assert_eq!(
            compare_actual_setting(&actual, ComparisonTarget::Desired(desired)),
            PowerSettingComparison::Differs
        );
    }

    #[cfg(windows)]
    #[test]
    fn configured_mode_comparison_targets_only_the_active_power_source() {
        let decision = PowerDecision {
            plan: PowerPlan::Balanced,
            mode: Some(PowerMode::BestPowerEfficiency),
        };
        let desired_mode = crate::power_management::power_mode_guid(PowerMode::BestPowerEfficiency);
        let other_mode = crate::power_management::power_mode_guid(PowerMode::Balanced);
        let mut ac_reading = SettingReadState::default();
        ac_reading.record(Ok(desired_mode));
        let mut dc_reading = SettingReadState::default();
        dc_reading.record(Ok(other_mode));

        assert_comparison_target(
            configured_mode_target(Some(decision), Some(1), true),
            ComparisonTarget::Desired(desired_mode),
        );
        assert_comparison_target(
            configured_mode_target(Some(decision), Some(1), false),
            ComparisonTarget::NotTargeted,
        );
        assert_comparison_target(
            configured_mode_target(Some(decision), Some(0), false),
            ComparisonTarget::Desired(desired_mode),
        );
        assert_comparison_target(
            configured_mode_target(Some(decision), Some(0), true),
            ComparisonTarget::NotTargeted,
        );
        assert_eq!(
            compare_actual_setting(
                &ac_reading,
                configured_mode_target(Some(decision), Some(1), true)
            ),
            PowerSettingComparison::Matches
        );
        assert_eq!(
            compare_actual_setting(
                &dc_reading,
                configured_mode_target(Some(decision), Some(1), false)
            ),
            PowerSettingComparison::NotTargeted
        );
        assert_eq!(
            compare_actual_setting(
                &dc_reading,
                configured_mode_target(Some(decision), Some(0), false)
            ),
            PowerSettingComparison::Differs
        );
        assert_eq!(
            compare_actual_setting(
                &ac_reading,
                configured_mode_target(Some(decision), Some(0), true)
            ),
            PowerSettingComparison::NotTargeted
        );
    }

    #[cfg(windows)]
    #[test]
    fn mode_none_marks_both_configured_modes_intentionally_unchanged() {
        let decision = PowerDecision {
            plan: PowerPlan::UltimatePerformance,
            mode: None,
        };
        let mut actual = SettingReadState::default();
        actual.record(Ok(crate::power_management::power_mode_guid(
            PowerMode::Balanced,
        )));

        for configured_for_ac in [true, false] {
            let target = configured_mode_target(Some(decision), Some(1), configured_for_ac);
            assert_comparison_target(target, ComparisonTarget::IntentionallyUnchanged);
            assert_eq!(
                compare_actual_setting(&actual, target),
                PowerSettingComparison::IntentionallyUnchanged
            );
        }
    }

    #[cfg(windows)]
    fn assert_comparison_target(actual: ComparisonTarget, expected: ComparisonTarget) {
        let matches = match (actual, expected) {
            (ComparisonTarget::Desired(actual), ComparisonTarget::Desired(expected)) => {
                crate::power_management::guids_equal(&actual, &expected)
            }
            (
                ComparisonTarget::IntentionallyUnchanged,
                ComparisonTarget::IntentionallyUnchanged,
            )
            | (ComparisonTarget::NotTargeted, ComparisonTarget::NotTargeted)
            | (ComparisonTarget::NoCurrentDecision, ComparisonTarget::NoCurrentDecision) => true,
            _ => false,
        };
        assert!(matches, "comparison target did not match expectation");
    }

    #[cfg(windows)]
    #[test]
    fn stale_actual_reading_reports_only_a_stale_last_known_comparison() {
        let desired = crate::power_management::power_plan_guid(PowerPlan::Balanced);
        let mut actual = SettingReadState::default();
        actual.record(Ok(desired));
        actual.record(Err(io::Error::other("refresh failed")));

        assert_eq!(
            compare_actual_setting(&actual, ComparisonTarget::Desired(desired)),
            PowerSettingComparison::StaleMatch
        );
        assert!(
            actual
                .display(crate::power_management::describe_power_plan_guid)
                .contains("(stale; refresh failed)")
        );

        let other_plan = crate::power_management::power_plan_guid(PowerPlan::UltimatePerformance);
        assert_eq!(
            compare_actual_setting(&actual, ComparisonTarget::Desired(other_plan)),
            PowerSettingComparison::StaleDiffers
        );
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_and_unknown_actual_values_are_not_reported_as_matches() {
        let desired_plan = crate::power_management::power_plan_guid(PowerPlan::Balanced);
        let mut unavailable = SettingReadState::default();
        unavailable.record(Err(io::Error::other("read failed")));
        assert_eq!(
            compare_actual_setting(&unavailable, ComparisonTarget::Desired(desired_plan)),
            PowerSettingComparison::Unavailable
        );

        let unknown_guid = GUID::from_u128(0x12345678_1234_5678_1234_567812345678);
        let mut unknown_plan = SettingReadState::default();
        unknown_plan.record(Ok(unknown_guid));
        assert_eq!(
            compare_actual_setting(&unknown_plan, ComparisonTarget::Desired(desired_plan)),
            PowerSettingComparison::Differs
        );
        assert!(
            unknown_plan
                .display(crate::power_management::describe_power_plan_guid)
                .contains("Unknown")
        );

        let desired_mode = crate::power_management::power_mode_guid(PowerMode::Balanced);
        let mut unknown_mode = SettingReadState::default();
        unknown_mode.record(Ok(unknown_guid));
        assert_eq!(
            compare_actual_setting(&unknown_mode, ComparisonTarget::Desired(desired_mode)),
            PowerSettingComparison::Differs
        );
        assert!(
            unknown_mode
                .display(crate::power_management::describe_power_mode_guid)
                .contains("Unknown")
        );
    }

    #[cfg(windows)]
    #[test]
    fn actual_setting_queries_keep_each_success_and_error_independent() {
        for failed_setting in 0..3 {
            let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
            state.borrow_mut().read_failures_remaining[failed_setting] = 1;

            assert!(app.refresh_actual_power_settings_if_due(Instant::now()));

            let readings = &app.actual_power_settings;
            let states = [
                &readings.active_power_plan,
                &readings.ac_power_mode,
                &readings.dc_power_mode,
            ];
            for (index, reading) in states.iter().enumerate() {
                if index == failed_setting {
                    assert!(reading.latest_value.is_none());
                    assert!(reading.latest_error.is_some());
                    assert_eq!(
                        reading.display(crate::power_management::describe_power_plan_guid),
                        "Unavailable (refresh failed)"
                    );
                } else {
                    assert!(reading.latest_value.is_some_and(|value| {
                        crate::power_management::guids_equal(&value, &MOCK_POWER_VALUES[index])
                    }));
                    assert!(reading.latest_error.is_none());
                }
            }
            assert_eq!(state.borrow().read_counts, [2, 2, 2]);
            assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
        }
    }

    #[cfg(windows)]
    #[test]
    fn failed_refresh_keeps_the_last_value_but_marks_it_stale() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        let first_refresh = Instant::now();
        assert!(app.refresh_actual_power_settings_if_due(first_refresh));
        let previous_value = app.actual_power_settings.active_power_plan.latest_value;
        assert!(
            app.actual_power_settings
                .active_power_plan
                .latest_error
                .is_none()
        );

        state.borrow_mut().read_failures_remaining[0] = 1;
        assert!(app.refresh_actual_power_settings_if_due(
            first_refresh + ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL
        ));

        let active_plan = &app.actual_power_settings.active_power_plan;
        assert!(matches!(
            (active_plan.latest_value, previous_value),
            (Some(current), Some(previous))
                if crate::power_management::guids_equal(&current, &previous)
        ));
        assert!(active_plan.latest_error.is_some());
        assert!(
            active_plan
                .display(crate::power_management::describe_power_plan_guid)
                .contains("(stale; refresh failed)")
        );
        assert!(
            app.dashboard_diagnostics()
                .iter()
                .any(
                    |diagnostic| diagnostic.source == "Actual active power plan read"
                        && diagnostic.message.contains("baseline read failed")
                )
        );
        assert!(
            app.actual_power_settings
                .ac_power_mode
                .latest_error
                .is_none()
        );
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);

        assert!(app.refresh_actual_power_settings_if_due(
            first_refresh + ACTUAL_POWER_SETTINGS_REFRESH_INTERVAL * 2
        ));
        assert!(
            app.actual_power_settings
                .active_power_plan
                .latest_error
                .is_none()
        );
        assert!(app.dashboard_diagnostics().is_empty());
        assert!(
            !app.actual_power_settings
                .active_power_plan
                .display(crate::power_management::describe_power_plan_guid)
                .contains("stale")
        );
    }

    #[cfg(windows)]
    #[test]
    fn actual_settings_are_not_queried_on_every_ui_logic_iteration() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        let first_refresh = Instant::now();

        assert!(app.refresh_actual_power_settings_if_due(first_refresh));
        let counts_after_refresh = state.borrow().read_counts;
        assert!(!app.refresh_actual_power_settings_if_due(first_refresh + Duration::from_secs(1)));
        assert_eq!(state.borrow().read_counts, counts_after_refresh);
        assert_eq!(counts_after_refresh, [2, 2, 2]);
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
    }

    fn candidate() -> GameEntry {
        GameEntry {
            id: GameId::XboxPackageFamilyName("ContosoGame_1234567890123".to_owned()),
            name: "Example Display Title".to_owned(),
            installation_dir: PathBuf::from(r"C:\Program Files\WindowsApps\Example"),
            executable_path: None,
            source: GameSource::Xbox,
        }
    }

    #[test]
    fn process_scan_status_requires_a_successful_scan_for_the_current_revision() {
        assert_eq!(
            derive_process_scan_status(true, false, Some(4), None, Some(4), None),
            ProcessScanStatus::Pending
        );
        assert_eq!(
            derive_process_scan_status(true, true, Some(4), None, Some(4), None),
            ProcessScanStatus::Failed
        );
        assert_eq!(
            derive_process_scan_status(true, false, Some(4), Some(3), Some(4), Some(2)),
            ProcessScanStatus::Pending
        );
        assert_eq!(
            derive_process_scan_status(true, false, Some(4), Some(4), Some(4), Some(0)),
            ProcessScanStatus::Complete {
                running_game_count: 0
            }
        );
        assert_eq!(
            derive_process_scan_status(false, false, None, None, None, None),
            ProcessScanStatus::Unavailable
        );
    }

    #[cfg(windows)]
    #[test]
    fn desired_power_settings_summary_never_labels_the_decision_as_current_settings() {
        use crate::power_management::{PowerDecision, PowerMode, PowerPlan};

        assert_eq!(
            super::desired_power_settings_summary(None, false, false, ProcessScanStatus::Pending),
            "Waiting for power status"
        );
        assert_eq!(
            super::desired_power_settings_summary(None, true, false, ProcessScanStatus::Failed),
            "Unavailable: game scan failed"
        );
        assert_eq!(
            super::desired_power_settings_summary(
                Some(PowerDecision {
                    plan: PowerPlan::UltimatePerformance,
                    mode: None,
                }),
                true,
                false,
                ProcessScanStatus::Complete {
                    running_game_count: 1
                }
            ),
            "Ultimate Performance plan - Configured mode unchanged"
        );
        assert_eq!(
            super::desired_power_settings_summary(
                Some(PowerDecision {
                    plan: PowerPlan::Balanced,
                    mode: Some(PowerMode::BestPowerEfficiency),
                }),
                true,
                false,
                ProcessScanStatus::Complete {
                    running_game_count: 0
                }
            ),
            "Balanced plan - Best power efficiency mode"
        );
    }

    #[cfg(windows)]
    fn scan_result(
        selection_revision: u64,
        outcome: std::io::Result<Vec<GameId>>,
    ) -> ProcessScanResult {
        ProcessScanResult {
            selection_revision,
            outcome,
        }
    }

    #[cfg(windows)]
    fn apply_owned_ac_settings(app: &mut PowerModeSwitcherApp) {
        let report = app.power_application.apply_decision(
            PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            },
            1,
        );
        assert!(report.errors.active_power_plan.is_none());
        assert!(report.errors.ac_power_mode.is_none());
    }

    #[cfg(windows)]
    fn mock_values_match(
        state: &Rc<RefCell<MockPowerSettingsState>>,
        expected: &[GUID; 3],
    ) -> bool {
        state
            .borrow()
            .values
            .iter()
            .zip(expected)
            .all(|(actual, expected)| crate::power_management::guids_equal(actual, expected))
    }

    #[cfg(windows)]
    #[test]
    fn shutdown_stops_monitor_before_restoring_settings() {
        let operations = RefCell::new(Vec::new());
        let report = stop_monitor_then_restore(
            || operations.borrow_mut().push("stop"),
            || {
                operations.borrow_mut().push("restore");
                PowerRestoreReport::default()
            },
        );

        assert_eq!(*operations.borrow(), ["stop", "restore"]);
        assert!(report.errors.active_power_plan.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn shutdown_restores_original_values_for_owned_settings() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);

        app.shutdown();

        assert!(mock_values_match(&state, &MOCK_POWER_VALUES));
        assert_eq!(state.borrow().setter_counts, [2, 2, 0]);
        assert!(app.shutting_down);
        let report = app.latest_power_restore_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_none());
        assert!(report.errors.ac_power_mode.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn shutdown_skips_external_changes_and_repeated_shutdown_does_not_rewrite() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);
        let external_plan = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f099);
        state.borrow_mut().values[0] = external_plan;

        app.shutdown();
        let first_counts = state.borrow().setter_counts;
        app.shutdown();

        assert!(crate::power_management::guids_equal(
            &state.borrow().values[0],
            &external_plan
        ));
        assert_eq!(state.borrow().setter_counts, first_counts);
        assert_eq!(first_counts, [1, 2, 0]);
        assert!(
            app.latest_power_restore_report
                .as_ref()
                .unwrap()
                .skipped_external_changes
                .active_power_plan
        );
    }

    #[cfg(windows)]
    #[test]
    fn restoration_failure_does_not_block_other_settings() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);
        state.borrow_mut().setter_failures[0] = true;

        app.shutdown();

        let report = app.latest_power_restore_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_none());
        assert!(crate::power_management::guids_equal(
            &state.borrow().values[1],
            &MOCK_POWER_VALUES[1]
        ));
        assert!(crate::power_management::guids_equal(
            &state.borrow().values[0],
            &crate::power_management::power_plan_guid(PowerPlan::Balanced)
        ));
    }

    #[cfg(windows)]
    #[test]
    fn failed_restoration_is_retried_without_repeating_successful_restoration() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);
        state.borrow_mut().setter_failures[0] = true;
        app.shutdown();
        assert!(
            app.latest_power_restore_report
                .as_ref()
                .unwrap()
                .errors
                .active_power_plan
                .is_some()
        );
        let counts_after_first_shutdown = state.borrow().setter_counts;

        state.borrow_mut().setter_failures[0] = false;
        app.shutdown();

        assert!(mock_values_match(&state, &MOCK_POWER_VALUES));
        assert_eq!(state.borrow().setter_counts, [3, 2, 0]);
        assert_eq!(counts_after_first_shutdown, [2, 2, 0]);
        let report = app.latest_power_restore_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_none());
        assert!(report.errors.ac_power_mode.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn drop_fallback_restores_when_normal_shutdown_was_not_called() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);

        drop(app);

        assert!(mock_values_match(&state, &MOCK_POWER_VALUES));
        assert_eq!(state.borrow().setter_counts, [2, 2, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn drop_fallback_retries_only_settings_left_owned_after_shutdown() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        apply_owned_ac_settings(&mut app);
        state.borrow_mut().setter_failures[0] = true;
        app.shutdown();
        assert_eq!(state.borrow().setter_counts, [2, 2, 0]);
        state.borrow_mut().setter_failures[0] = false;

        drop(app);

        assert!(mock_values_match(&state, &MOCK_POWER_VALUES));
        assert_eq!(state.borrow().setter_counts, [3, 2, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn no_refresh_decision_or_retry_runs_after_shutdown_starts() {
        let (mut app, state) = app_with_mock_backend([0; 3], [true; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let retry_deadline = app.power_retry_deadlines.active_power_plan.unwrap();
        app.shutdown();
        let counts_after_shutdown = state.borrow().setter_counts;
        let mut status_reads = 0;

        assert!(!app.refresh_ac_line_status_if_due(
            retry_deadline + POWER_APPLICATION_RETRY_INTERVAL,
            || {
                status_reads += 1;
                Ok(0)
            }
        ));
        app.poll_process_monitor();
        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0),
            None
        );
        assert_eq!(app.evaluate_power_decision(), None);
        assert!(!app.retry_failed_power_settings_if_due(
            retry_deadline + POWER_APPLICATION_RETRY_INTERVAL,
            Some(0)
        ));
        app.apply_new_power_decision(
            PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            },
            (1, false),
            0,
            retry_deadline,
        );

        assert_eq!(status_reads, 0);
        assert_eq!(state.borrow().setter_counts, counts_after_shutdown);
    }

    #[cfg(windows)]
    #[test]
    fn pending_scan_is_not_empty_and_successful_empty_scan_is_evaluated() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        assert_eq!(app.latest_running_game_ids, None);
        assert_eq!(app.evaluate_power_decision(), None);
        assert_eq!(app.power_coordinator.latest_decision(), None);
        assert!(app.latest_power_application_report.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);

        app.expected_process_selection_revision = Some(0);
        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0),
            None
        );
        assert_eq!(app.latest_running_game_ids, Some(Vec::new()));
        assert_eq!(app.power_coordinator.latest_decision(), None);

        app.ac_line_status = Some(1);
        assert_eq!(
            app.evaluate_power_decision(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );
        assert!(app.latest_power_application_report.is_some());
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn process_scan_error_leaves_game_state_unavailable_and_makes_no_decision() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        assert_eq!(
            app.accept_process_scan_result(
                scan_result(0, Err(std::io::Error::other("scan failed"))),
                0,
            ),
            None
        );
        assert_eq!(app.latest_running_game_ids, None);
        assert_eq!(app.latest_process_error.as_deref(), Some("scan failed"));
        assert_eq!(app.power_coordinator.latest_decision(), None);
        assert!(app.latest_power_application_report.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn stale_process_scan_result_is_ignored() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(1);

        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 1),
            None
        );
        assert_eq!(app.latest_running_game_ids, None);
        assert_eq!(app.power_coordinator.latest_decision(), None);
        assert!(app.latest_power_application_report.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn repeated_process_results_do_not_report_an_unchanged_decision() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        let result = || scan_result(0, Ok(Vec::new()));

        assert!(app.accept_process_scan_result(result(), 0).is_some());
        assert_eq!(app.accept_process_scan_result(result(), 0), None);
        assert_eq!(
            app.power_coordinator.latest_decision(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );
        assert!(app.latest_power_application_report.is_some());
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn dashboard_comparison_decision_survives_successful_application_without_retry_state() {
        let (app, decision) = app_with_successfully_applied_decision();

        assert!(app.pending_power_decision.is_none());
        assert_eq!(app.current_valid_power_decision(Some(4)), Some(decision));
    }

    #[cfg(windows)]
    #[test]
    fn dashboard_comparison_rejects_stale_or_invalid_decision_inputs() {
        let (mut stale_scan, _) = app_with_successfully_applied_decision();
        stale_scan.latest_process_scan_revision = Some(3);
        assert_eq!(stale_scan.current_valid_power_decision(Some(4)), None);

        let (mut stale_selection, _) = app_with_successfully_applied_decision();
        stale_selection.expected_process_selection_revision = Some(3);
        assert_eq!(stale_selection.current_valid_power_decision(Some(4)), None);

        let (mut failed_scan, _) = app_with_successfully_applied_decision();
        failed_scan.latest_process_error = Some("scan failed".to_owned());
        assert_eq!(failed_scan.current_valid_power_decision(Some(4)), None);

        let (mut failed_power_status, _) = app_with_successfully_applied_decision();
        failed_power_status.latest_power_error = Some("power status failed".to_owned());
        assert_eq!(
            failed_power_status.current_valid_power_decision(Some(4)),
            None
        );

        let (mut invalid_power_status, _) = app_with_successfully_applied_decision();
        invalid_power_status.ac_line_status = Some(255);
        assert_eq!(
            invalid_power_status.current_valid_power_decision(Some(4)),
            None
        );

        let (mut stale_power_status, _) = app_with_successfully_applied_decision();
        stale_power_status.last_power_status_refresh =
            Some(Instant::now() - POWER_STATUS_REFRESH_INTERVAL);
        assert_eq!(
            stale_power_status.current_valid_power_decision(Some(4)),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );

        let (mut changed_inputs, _) = app_with_successfully_applied_decision();
        changed_inputs.ac_line_status = Some(0);
        assert_eq!(changed_inputs.current_valid_power_decision(Some(4)), None);
    }

    #[cfg(windows)]
    #[test]
    fn coordinator_none_does_not_apply_when_inputs_change_but_decision_does_not() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(0);
        app.expected_process_selection_revision = Some(0);

        assert!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0)
                .is_some()
        );
        assert_eq!(state.borrow().setter_counts, [1, 0, 1]);

        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(vec![GameId::SteamAppId(10)])), 0,),
            None
        );
        assert_eq!(app.last_evaluated_power_inputs, Some((0, true)));
        assert_eq!(state.borrow().setter_counts, [1, 0, 1]);
    }

    #[cfg(windows)]
    #[test]
    fn mode_none_decision_does_not_invoke_configured_mode_setters() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(vec![GameId::SteamAppId(10)])), 0),
            Some(PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            })
        );

        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.errors.ac_power_mode.is_none());
        assert!(report.errors.dc_power_mode.is_none());
        assert_eq!(state.borrow().setter_counts, [1, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn partial_application_failures_are_retained_independently() {
        let (mut app, state) = app_with_mock_backend([0; 3], [true, false, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);

        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_none());
        assert!(report.errors.dc_power_mode.is_none());
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn ownership_relinquishment_is_retained_in_the_latest_report() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        let external_plan = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f004);
        state.borrow_mut().values[0] = external_plan;
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);

        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.ownership_relinquished.active_power_plan);
        assert!(!report.ownership_relinquished.ac_power_mode);
        assert_eq!(state.borrow().setter_counts, [0, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn failed_baseline_read_blocks_only_its_setting_from_being_written() {
        let (mut app, state) = app_with_mock_backend([2, 0, 0], [false; 3]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);

        assert!(app.baseline_capture_errors.active_power_plan.is_some());
        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_some());
        assert!(report.errors.ac_power_mode.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn invalid_ac_status_does_not_trigger_application() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false; 3]);
        app.ac_line_status = Some(255);
        app.expected_process_selection_revision = Some(0);

        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0),
            None
        );

        assert!(app.latest_power_application_report.is_none());
        assert_eq!(state.borrow().setter_counts, [0, 0, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn baseline_error_clears_when_application_retries_and_captures_successfully() {
        let (mut app, state) = app_with_mock_backend([1, 0, 0], [true, false, false]);
        assert!(app.baseline_capture_errors.active_power_plan.is_some());
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);

        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);

        assert!(app.baseline_capture_errors.active_power_plan.is_none());
        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.errors.active_power_plan.is_some());
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn transient_setting_failure_retries_after_its_deadline_and_clears_on_success() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, true, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);

        let deadline = app.power_retry_deadlines.ac_power_mode.unwrap();
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
        assert!(
            app.latest_power_application_report
                .as_ref()
                .unwrap()
                .errors
                .ac_power_mode
                .is_some()
        );
        assert!(app.dashboard_diagnostics().iter().any(|diagnostic| {
            diagnostic.source == "Power-setting application: AC power mode"
                && diagnostic.message == "setter failed for 1"
        }));
        assert!(
            app.retry_wake_after(deadline - Duration::from_millis(1), Some(0))
                .is_some()
        );
        assert!(
            !app.retry_failed_power_settings_if_due(deadline - Duration::from_millis(1), Some(0))
        );

        state.borrow_mut().setter_failures[1] = false;
        assert!(app.retry_failed_power_settings_if_due(deadline, Some(0)));
        assert_eq!(state.borrow().setter_counts, [1, 2, 0]);
        assert!(
            app.latest_power_application_report
                .as_ref()
                .unwrap()
                .errors
                .ac_power_mode
                .is_none()
        );
        assert!(
            !app.dashboard_diagnostics().iter().any(|diagnostic| {
                diagnostic.source == "Power-setting application: AC power mode"
            })
        );
        assert_eq!(app.power_retry_deadlines.ac_power_mode, None);
        assert!(!app.retry_failed_power_settings_if_due(
            deadline + POWER_APPLICATION_RETRY_INTERVAL,
            Some(0)
        ));
        assert_eq!(state.borrow().setter_counts, [1, 2, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn retrying_one_failed_setting_does_not_rewrite_a_successful_setting() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, true, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let deadline = app.power_retry_deadlines.ac_power_mode.unwrap();

        state.borrow_mut().setter_failures[1] = false;
        assert!(app.retry_failed_power_settings_if_due(deadline, Some(0)));

        assert_eq!(state.borrow().setter_counts, [1, 2, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn dc_mode_failure_retries_without_touching_ac_mode() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, false, true]);
        app.ac_line_status = Some(0);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let deadline = app.power_retry_deadlines.dc_power_mode.unwrap();

        state.borrow_mut().setter_failures[2] = false;
        assert!(app.retry_failed_power_settings_if_due(deadline, Some(0)));

        assert_eq!(state.borrow().setter_counts, [1, 0, 2]);
        assert!(
            app.latest_power_application_report
                .as_ref()
                .unwrap()
                .errors
                .dc_power_mode
                .is_none()
        );
    }

    #[cfg(windows)]
    #[test]
    fn retry_can_capture_missing_baseline_and_clear_its_error() {
        let (mut app, state) = app_with_mock_backend([2, 0, 0], [true, false, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        assert!(app.baseline_capture_errors.active_power_plan.is_some());
        assert!(
            app.latest_power_application_report
                .as_ref()
                .unwrap()
                .errors
                .active_power_plan
                .is_some()
        );
        let deadline = app.power_retry_deadlines.active_power_plan.unwrap();

        state.borrow_mut().setter_failures[0] = false;
        assert!(app.retry_failed_power_settings_if_due(deadline, Some(0)));

        assert!(app.baseline_capture_errors.active_power_plan.is_none());
        assert!(
            app.latest_power_application_report
                .as_ref()
                .unwrap()
                .errors
                .active_power_plan
                .is_none()
        );
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn unavailable_plan_recheck_is_slower_than_other_setting_retries() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, true, false]);
        state.borrow_mut().unavailable_power_plan = true;
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        let before_application = Instant::now();
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let after_application = Instant::now();

        let plan_deadline = app.power_retry_deadlines.active_power_plan.unwrap();
        let mode_deadline = app.power_retry_deadlines.ac_power_mode.unwrap();
        assert!(plan_deadline > mode_deadline);
        assert!(plan_deadline >= before_application + UNAVAILABLE_POWER_PLAN_RECHECK_INTERVAL);
        assert!(plan_deadline <= after_application + UNAVAILABLE_POWER_PLAN_RECHECK_INTERVAL);

        assert!(app.retry_failed_power_settings_if_due(mode_deadline, Some(0)));
        assert_eq!(state.borrow().setter_counts, [1, 2, 0]);
        let next_mode_deadline = app.power_retry_deadlines.ac_power_mode.unwrap();
        state.borrow_mut().setter_failures[1] = false;
        assert!(app.retry_failed_power_settings_if_due(next_mode_deadline, Some(0)));
        assert_eq!(state.borrow().setter_counts, [1, 3, 0]);
        assert!(app.power_retry_deadlines.active_power_plan.is_some());
        let report = app.latest_power_application_report.as_ref().unwrap();
        assert_eq!(
            report.errors.active_power_plan.as_ref().unwrap().kind(),
            io::ErrorKind::NotFound
        );
        assert!(report.errors.ac_power_mode.is_none());
    }

    #[cfg(windows)]
    #[test]
    fn relinquished_setting_is_not_retried_after_external_change() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, true, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let deadline = app.power_retry_deadlines.ac_power_mode.unwrap();

        state.borrow_mut().values[1] = GUID::from_u128(0x10203040_5060_7080_90a0_b0c0d0e0f099);
        state.borrow_mut().setter_failures[1] = false;
        assert!(app.retry_failed_power_settings_if_due(deadline, Some(0)));
        let report = app.latest_power_application_report.as_ref().unwrap();
        assert!(report.ownership_relinquished.ac_power_mode);
        assert!(report.errors.ac_power_mode.is_none());
        assert_eq!(app.power_retry_deadlines.ac_power_mode, None);

        assert!(!app.retry_failed_power_settings_if_due(
            deadline + POWER_APPLICATION_RETRY_INTERVAL * 2,
            Some(0)
        ));
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn retries_pause_when_ac_or_process_scan_is_unavailable() {
        let (mut app, state) = app_with_mock_backend([0; 3], [true, false, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let deadline = app.power_retry_deadlines.active_power_plan.unwrap();
        state.borrow_mut().setter_failures[0] = false;

        app.ac_line_status = None;
        assert!(!app.retry_failed_power_settings_if_due(deadline, Some(0)));
        app.ac_line_status = Some(1);
        app.latest_running_game_ids = None;
        assert!(!app.retry_failed_power_settings_if_due(deadline, Some(0)));
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn stale_process_result_cannot_enable_a_retry() {
        let (mut app, state) = app_with_mock_backend([0; 3], [true, false, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let deadline = app.power_retry_deadlines.active_power_plan.unwrap();
        state.borrow_mut().setter_failures[0] = false;

        app.latest_running_game_ids = None;
        app.latest_process_scan_revision = None;
        app.expected_process_selection_revision = Some(1);
        assert_eq!(
            app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 1),
            None
        );
        assert!(!app.retry_failed_power_settings_if_due(deadline, Some(1)));
        assert_eq!(state.borrow().setter_counts, [1, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn new_decision_replaces_pending_retry_state() {
        let (mut app, state) = app_with_mock_backend([0; 3], [false, true, false]);
        app.ac_line_status = Some(1);
        app.expected_process_selection_revision = Some(0);
        app.accept_process_scan_result(scan_result(0, Ok(Vec::new())), 0);
        let previous_mode_deadline = app.power_retry_deadlines.ac_power_mode.unwrap();
        assert_eq!(
            app.pending_power_decision.unwrap().decision,
            PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            }
        );

        app.accept_process_scan_result(scan_result(0, Ok(vec![GameId::SteamAppId(1234)])), 0);
        assert_eq!(
            app.pending_power_decision.unwrap().decision,
            PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            }
        );
        assert_eq!(app.power_retry_deadlines.ac_power_mode, None);
        assert!(!app.retry_failed_power_settings_if_due(
            previous_mode_deadline + POWER_APPLICATION_RETRY_INTERVAL,
            Some(0)
        ));
        assert_eq!(state.borrow().setter_counts, [2, 1, 0]);
    }

    #[cfg(windows)]
    #[test]
    fn power_status_refresh_is_throttled_without_calling_the_windows_api() {
        let mut app = app();
        let start = Instant::now();
        let mut reads = 0;

        assert!(app.refresh_ac_line_status_if_due(start, || {
            reads += 1;
            Ok(1)
        }));
        assert!(!app.refresh_ac_line_status_if_due(
            start + POWER_STATUS_REFRESH_INTERVAL - Duration::from_secs(1),
            || {
                reads += 1;
                Ok(0)
            }
        ));
        assert!(
            app.refresh_ac_line_status_if_due(start + POWER_STATUS_REFRESH_INTERVAL, || {
                reads += 1;
                Ok(0)
            })
        );

        assert_eq!(reads, 2);
        assert_eq!(app.ac_line_status, Some(0));
    }

    #[cfg(windows)]
    #[test]
    fn failed_or_invalid_power_status_refresh_clears_stale_status() {
        let mut app = app();
        app.latest_running_game_ids = Some(Vec::new());
        app.expected_process_selection_revision = Some(0);
        app.latest_process_scan_revision = Some(0);
        app.ac_line_status = Some(1);
        assert!(app.evaluate_power_decision().is_some());

        let start = Instant::now();
        assert!(app.refresh_ac_line_status_if_due(start, || {
            Err(std::io::Error::other("status unavailable"))
        }));
        assert_eq!(app.ac_line_status, None);
        assert_eq!(app.evaluate_power_decision(), None);

        assert!(
            app.refresh_ac_line_status_if_due(start + POWER_STATUS_REFRESH_INTERVAL, || Ok(255))
        );
        assert_eq!(app.ac_line_status, None);
        assert_eq!(app.evaluate_power_decision(), None);
    }

    #[test]
    fn searches_xbox_candidate_display_and_package_names_case_insensitively() {
        let candidate = candidate();

        assert!(candidate_matches_search(&candidate, "DISPLAY"));
        assert!(candidate_matches_search(&candidate, "contosogame"));
        assert!(!candidate_matches_search(&candidate, "unrelated"));
        assert!(candidate_matches_search(&candidate, "  "));
    }

    #[test]
    fn canceling_launcher_confirmation_leaves_the_library_unchanged() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("HoYoPlay.exe");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut app = app();

        app.request_manual_game_add(executable_path);
        assert!(app.pending_launcher_confirmation.is_some());
        assert!(app.game_picker_application.games().is_empty());

        app.cancel_launcher_add();

        assert!(app.pending_launcher_confirmation.is_none());
        assert!(app.game_picker_application.games().is_empty());
    }

    #[test]
    fn confirming_launcher_addition_adds_and_saves_the_executable() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("NetmarbleLauncher.exe");
        let library_path = fixture.path.join("game-library.json");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut app = app();

        app.request_manual_game_add(executable_path.clone());
        app.confirm_launcher_add(|application, path| {
            add_manual_game_with_save(&mut application.picker, path, |picker| {
                picker.save_to_path(&library_path)
            })
        });

        assert!(app.pending_launcher_confirmation.is_none());
        assert_eq!(app.game_picker_application.games().len(), 1);
        assert_eq!(app.feedback.as_ref().unwrap().0, FeedbackKind::Added);

        let mut reloaded = GamePicker::default();
        reloaded.reload_from_path(&library_path).unwrap();
        assert_eq!(reloaded.games().len(), 1);
        assert_eq!(reloaded.games()[0].name, "NetmarbleLauncher");
    }

    #[test]
    fn manual_add_feedback_distinguishes_additions_duplicates_and_errors() {
        let mut app = app();
        let executable_path = PathBuf::from("Example.exe");

        app.add_manual_executable_with(&executable_path, |_, _| Ok(true));
        assert_eq!(app.feedback.as_ref().unwrap().0, FeedbackKind::Added);

        app.add_manual_executable_with(&executable_path, |_, _| Ok(false));
        assert_eq!(app.feedback.as_ref().unwrap().0, FeedbackKind::Duplicate);

        app.add_manual_executable_with(&executable_path, |_, _| {
            Err(std::io::Error::other("save failed"))
        });
        assert_eq!(app.feedback.as_ref().unwrap().0, FeedbackKind::Error);
    }
}
