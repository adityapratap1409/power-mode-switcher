use std::io;

use crate::game_library::GameId;
use crate::power_management::{PowerDecision, decide_power_actions};

#[derive(Debug, Default)]
pub(crate) struct PowerCoordinator {
    latest_decision: Option<PowerDecision>,
}

impl PowerCoordinator {
    pub(crate) fn update(
        &mut self,
        ac_line_status: u8,
        running_game_ids: Option<Vec<GameId>>,
    ) -> io::Result<Option<PowerDecision>> {
        let Some(running_game_ids) = running_game_ids else {
            decide_power_actions(ac_line_status, false)?;
            return Ok(None);
        };

        let decision = decide_power_actions(ac_line_status, !running_game_ids.is_empty())?;
        if self.latest_decision == Some(decision) {
            return Ok(None);
        }

        self.latest_decision = Some(decision);
        Ok(Some(decision))
    }

    pub(crate) fn latest_decision(&self) -> Option<PowerDecision> {
        self.latest_decision
    }
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::PowerCoordinator;
    use crate::game_library::GameId;
    use crate::power_management::{PowerDecision, PowerMode, PowerPlan};

    fn running_game() -> Vec<GameId> {
        vec![GameId::SteamAppId(1234)]
    }

    #[test]
    fn battery_without_running_game_selects_balanced_and_efficiency() {
        let mut coordinator = PowerCoordinator::default();

        assert_eq!(
            coordinator.update(0, Some(Vec::new())).unwrap(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::BestPowerEfficiency),
            })
        );
    }

    #[test]
    fn battery_with_running_game_selects_balanced_and_efficiency() {
        let mut coordinator = PowerCoordinator::default();

        assert_eq!(
            coordinator.update(0, Some(running_game())).unwrap(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::BestPowerEfficiency),
            })
        );
    }

    #[test]
    fn ac_without_running_game_selects_balanced_plan_and_mode() {
        let mut coordinator = PowerCoordinator::default();

        assert_eq!(
            coordinator.update(1, Some(Vec::new())).unwrap(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );
    }

    #[test]
    fn ac_with_running_game_selects_ultimate_performance_without_mode_change() {
        let mut coordinator = PowerCoordinator::default();

        assert_eq!(
            coordinator.update(1, Some(running_game())).unwrap(),
            Some(PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            })
        );
    }

    #[test]
    fn empty_successful_scan_is_distinct_from_unavailable_scan() {
        let mut coordinator = PowerCoordinator::default();

        assert_eq!(coordinator.update(1, None).unwrap(), None);
        assert_eq!(coordinator.latest_decision(), None);
        assert_eq!(
            coordinator.update(1, Some(Vec::new())).unwrap(),
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );
    }

    #[test]
    fn unknown_ac_line_status_returns_error_without_a_decision() {
        let mut coordinator = PowerCoordinator::default();

        let result = coordinator.update(255, Some(Vec::new()));

        assert!(matches!(
            result,
            Err(error) if error.kind() == io::ErrorKind::InvalidData
        ));
        assert_eq!(coordinator.latest_decision(), None);
    }

    #[test]
    fn repeated_identical_inputs_do_not_report_a_new_decision() {
        let mut coordinator = PowerCoordinator::default();
        let first = coordinator.update(1, Some(Vec::new())).unwrap();

        assert!(first.is_some());
        assert_eq!(coordinator.update(1, Some(Vec::new())).unwrap(), None);
        assert_eq!(coordinator.latest_decision(), first);
    }

    #[test]
    fn changed_inputs_report_and_store_a_new_decision() {
        let mut coordinator = PowerCoordinator::default();
        let first = coordinator.update(1, Some(Vec::new())).unwrap();
        let changed = coordinator.update(1, Some(running_game())).unwrap();

        assert_eq!(
            first,
            Some(PowerDecision {
                plan: PowerPlan::Balanced,
                mode: Some(PowerMode::Balanced),
            })
        );
        assert_eq!(
            changed,
            Some(PowerDecision {
                plan: PowerPlan::UltimatePerformance,
                mode: None,
            })
        );
        assert_eq!(coordinator.latest_decision(), changed);
    }
}
