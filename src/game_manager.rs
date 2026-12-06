use std::collections::BTreeMap;

use crate::epic_discovery;
use crate::game_library::{GameEntry, GameId, GameLibrary, GameSource};
use crate::steam_discovery;
use crate::xbox_discovery::{self, XboxAppCandidate};

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DiscoveryCounts {
    pub steam_games: usize,
    pub epic_games: usize,
    pub xbox_candidates: usize,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameManagerReport {
    pub counts: DiscoveryCounts,
    pub total_unique_entries: usize,
    pub xbox_candidates: Vec<GameEntry>,
    pub warnings: Vec<String>,
}

pub fn discover_all_games(library: &mut GameLibrary) -> GameManagerReport {
    merge_discoveries(
        library,
        steam_discovery::discover_steam_games(),
        epic_discovery::discover_epic_games(),
        xbox_discovery::discover_xbox_app_candidates(),
    )
}

pub(crate) fn merge_discoveries(
    library: &mut GameLibrary,
    steam_report: steam_discovery::DiscoveryReport,
    epic_report: epic_discovery::DiscoveryReport,
    xbox_report: xbox_discovery::DiscoveryReport,
) -> GameManagerReport {
    let mut warnings = Vec::new();
    append_warnings(&mut warnings, "Steam", steam_report.warnings);
    append_warnings(&mut warnings, "Epic", epic_report.warnings);
    append_warnings(
        &mut warnings,
        "Xbox / Microsoft Store",
        xbox_report.warnings,
    );

    let mut entries = BTreeMap::<GameId, GameEntry>::new();
    add_source_games(
        &mut entries,
        &mut warnings,
        "Steam",
        GameSource::Steam,
        steam_report.games,
    );
    add_source_games(
        &mut entries,
        &mut warnings,
        "Epic",
        GameSource::Epic,
        epic_report.games,
    );

    for candidate in xbox_report.candidates {
        let package_family_name = candidate.package_family_name.clone();
        match xbox_candidate_to_game_entry(candidate) {
            Ok(game) => {
                entries.entry(game.id.clone()).or_insert(game);
            }
            Err(error) => warnings.push(format!(
                "Skipped Xbox app candidate {package_family_name}: {error}"
            )),
        }
    }

    let total_unique_entries = entries.len();
    let mut report = GameManagerReport {
        total_unique_entries,
        warnings,
        ..GameManagerReport::default()
    };

    for game in entries.into_values() {
        match game.source {
            GameSource::Steam => {
                report.counts.steam_games += 1;
                library.add_or_update_game(game);
            }
            GameSource::Epic => {
                report.counts.epic_games += 1;
                library.add_or_update_game(game);
            }
            GameSource::Xbox => {
                report.counts.xbox_candidates += 1;
                report.xbox_candidates.push(game);
            }
            GameSource::Manual => {}
        }
    }

    report.warnings.sort_unstable();
    report
}

fn add_source_games(
    entries: &mut BTreeMap<GameId, GameEntry>,
    warnings: &mut Vec<String>,
    source_name: &str,
    expected_source: GameSource,
    games: Vec<GameEntry>,
) {
    for game in games {
        if game.source != expected_source {
            warnings.push(format!(
                "Skipped {source_name} discovery entry {:?} with unexpected source {:?}.",
                game.id, game.source
            ));
            continue;
        }

        entries.entry(game.id.clone()).or_insert(game);
    }
}

fn append_warnings(warnings: &mut Vec<String>, source: &str, source_warnings: Vec<String>) {
    warnings.extend(
        source_warnings
            .into_iter()
            .map(|warning| format!("{source} discovery: {warning}")),
    );
}

fn xbox_candidate_to_game_entry(candidate: XboxAppCandidate) -> Result<GameEntry, String> {
    let package_family_name = candidate.package_family_name.trim();
    if !xbox_discovery::is_valid_package_family_name(package_family_name) {
        return Err("invalid or missing package family name".to_owned());
    }

    let package_name = candidate.package_name.trim();
    if package_name.is_empty() {
        return Err("missing package name".to_owned());
    }

    let installation_dir = candidate
        .installation_dir
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| "missing installation directory".to_owned())?;
    let metadata = std::fs::metadata(&installation_dir).map_err(|error| {
        format!(
            "installation directory {} does not exist or cannot be inspected: {error}",
            installation_dir.display()
        )
    })?;
    if !metadata.is_dir() {
        return Err(format!(
            "installation path is not a directory: {}",
            installation_dir.display()
        ));
    }

    let name = if candidate.display_name.trim().is_empty() {
        package_name
    } else {
        candidate.display_name.trim()
    };

    Ok(GameEntry {
        id: GameId::XboxPackageFamilyName(package_family_name.to_owned()),
        name: name.to_owned(),
        installation_dir,
        executable_path: candidate.executable_path,
        source: GameSource::Xbox,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::epic_discovery;
    use crate::game_library::{GameEntry, GameId, GameLibrary, GameSource};
    use crate::steam_discovery;
    use crate::xbox_discovery;

    use super::{DiscoveryCounts, merge_discoveries, xbox_candidate_to_game_entry};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "power-mode-switcher-game-manager-test-{}-{fixture_id}",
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

    fn game(id: GameId, name: &str, source: GameSource) -> GameEntry {
        GameEntry {
            id,
            name: name.to_owned(),
            installation_dir: PathBuf::from(format!("games/{name}")),
            executable_path: None,
            source,
        }
    }

    fn xbox_candidate(
        package_family_name: &str,
        installation_dir: Option<PathBuf>,
    ) -> xbox_discovery::XboxAppCandidate {
        xbox_discovery::XboxAppCandidate {
            package_family_name: package_family_name.to_owned(),
            package_name: "StorePackage".to_owned(),
            display_name: "Store Candidate".to_owned(),
            publisher: None,
            publisher_display_name: None,
            package_full_name: None,
            version: None,
            installation_dir,
            executable_path: None,
        }
    }

    #[test]
    fn rejects_xbox_candidate_with_invalid_package_family_name() {
        let fixture = TestDirectory::new();
        let candidate = xbox_candidate("not-a-package-family-name", Some(fixture.path.clone()));

        let error = xbox_candidate_to_game_entry(candidate).unwrap_err();

        assert!(error.contains("invalid or missing package family name"));
    }

    #[test]
    fn rejects_xbox_candidate_with_missing_installation_directory() {
        let candidate = xbox_candidate("Missing_1234567890123", None);

        let error = xbox_candidate_to_game_entry(candidate).unwrap_err();

        assert!(error.contains("missing installation directory"));
    }

    #[test]
    fn rejects_xbox_candidate_with_nonexistent_installation_directory() {
        let fixture = TestDirectory::new();
        let candidate = xbox_candidate("Missing_1234567890123", Some(fixture.path.join("missing")));

        let error = xbox_candidate_to_game_entry(candidate).unwrap_err();

        assert!(error.contains("does not exist"));
    }

    #[test]
    fn rejects_xbox_candidate_with_file_as_installation_path() {
        let fixture = TestDirectory::new();
        let installation_path = fixture.path.join("not-a-directory");
        fs::write(&installation_path, b"fixture").unwrap();
        let candidate = xbox_candidate("FilePath_1234567890123", Some(installation_path));

        let error = xbox_candidate_to_game_entry(candidate).unwrap_err();

        assert!(error.contains("not a directory"));
    }

    #[test]
    fn converts_valid_xbox_candidate_and_falls_back_to_package_name() {
        let fixture = TestDirectory::new();
        let mut candidate = xbox_candidate("Valid_1234567890123", Some(fixture.path.clone()));
        candidate.display_name = "  ".to_owned();

        let game = xbox_candidate_to_game_entry(candidate).unwrap();

        assert_eq!(
            game.id,
            GameId::XboxPackageFamilyName("Valid_1234567890123".to_owned())
        );
        assert_eq!(game.name, "StorePackage");
        assert_eq!(game.installation_dir, fixture.path);
        assert_eq!(game.executable_path, None);
        assert_eq!(game.source, GameSource::Xbox);
    }

    fn merge(
        library: &mut GameLibrary,
        steam_games: Vec<GameEntry>,
        steam_warnings: Vec<String>,
        epic_games: Vec<GameEntry>,
        epic_warnings: Vec<String>,
        xbox_candidates: Vec<xbox_discovery::XboxAppCandidate>,
        xbox_warnings: Vec<String>,
    ) -> super::GameManagerReport {
        merge_discoveries(
            library,
            steam_discovery::DiscoveryReport {
                games: steam_games,
                warnings: steam_warnings,
            },
            epic_discovery::DiscoveryReport {
                games: epic_games,
                warnings: epic_warnings,
            },
            xbox_discovery::DiscoveryReport {
                candidates: xbox_candidates,
                warnings: xbox_warnings,
            },
        )
    }

    #[test]
    fn merges_games_from_steam_and_epic_and_reports_source_counts() {
        let mut library = GameLibrary::default();

        let report = merge(
            &mut library,
            vec![game(
                GameId::SteamAppId(10),
                "Steam Game",
                GameSource::Steam,
            )],
            Vec::new(),
            vec![game(
                GameId::EpicAppId("epic-game".to_owned()),
                "Epic Game",
                GameSource::Epic,
            )],
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert_eq!(
            report.counts,
            DiscoveryCounts {
                steam_games: 1,
                epic_games: 1,
                xbox_candidates: 0,
            }
        );
        assert_eq!(report.total_unique_entries, 2);
        assert_eq!(library.games().len(), 2);
    }

    #[test]
    fn deduplicates_discoveries_by_game_id() {
        let mut library = GameLibrary::default();
        let repeated_game = game(GameId::SteamAppId(10), "Steam Game", GameSource::Steam);

        let report = merge(
            &mut library,
            vec![repeated_game.clone(), repeated_game],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert_eq!(report.counts.steam_games, 1);
        assert_eq!(report.total_unique_entries, 1);
        assert_eq!(library.games().len(), 1);
    }

    #[test]
    fn discovery_updates_preserve_selection_and_do_not_select_new_games() {
        let mut library = GameLibrary::default();
        let existing = game(GameId::SteamAppId(10), "Old Name", GameSource::Steam);
        let selected_id = existing.id.clone();
        library.add_or_update_game(existing);
        library.select_game(&selected_id).unwrap();

        merge(
            &mut library,
            vec![
                game(GameId::SteamAppId(10), "Updated Name", GameSource::Steam),
                game(GameId::SteamAppId(11), "New Game", GameSource::Steam),
            ],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert!(library.is_selected(&selected_id));
        assert_eq!(
            library
                .games()
                .into_iter()
                .find(|entry| entry.id == selected_id)
                .unwrap()
                .name,
            "Updated Name"
        );
        assert!(!library.is_selected(&GameId::SteamAppId(11)));
        assert_eq!(library.selected_games().len(), 1);
    }

    #[test]
    fn partial_source_failures_keep_other_results_and_warnings() {
        let mut library = GameLibrary::default();

        let report = merge(
            &mut library,
            Vec::new(),
            vec!["Steam could not be located".to_owned()],
            vec![game(
                GameId::EpicAppId("epic-game".to_owned()),
                "Epic Game",
                GameSource::Epic,
            )],
            Vec::new(),
            Vec::new(),
            vec!["PowerShell unavailable".to_owned()],
        );

        assert_eq!(report.counts.epic_games, 1);
        assert_eq!(library.games().len(), 1);
        assert_eq!(report.warnings.len(), 2);
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Steam discovery"))
        );
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("Xbox / Microsoft Store discovery"))
        );
    }

    #[test]
    fn manual_games_remain_in_the_library() {
        let mut library = GameLibrary::default();
        let manual_game = game(
            GameId::ManualPath(PathBuf::from("custom/Manual.exe")),
            "Manual Game",
            GameSource::Manual,
        );
        let manual_id = manual_game.id.clone();
        library.add_or_update_game(manual_game);

        merge(
            &mut library,
            vec![game(
                GameId::SteamAppId(10),
                "Steam Game",
                GameSource::Steam,
            )],
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
        );

        assert!(library.games().iter().any(|entry| entry.id == manual_id));
        assert_eq!(library.games().len(), 2);
    }

    #[test]
    fn valid_xbox_packages_are_reported_as_candidates_but_not_added_as_games() {
        let fixture = TestDirectory::new();
        let valid_installation_dir = fixture.path.join("Game");
        fs::create_dir(&valid_installation_dir).unwrap();
        let mut library = GameLibrary::default();

        let report = merge(
            &mut library,
            Vec::new(),
            Vec::new(),
            Vec::new(),
            Vec::new(),
            vec![
                xbox_candidate("Game_1234567890123", Some(valid_installation_dir)),
                xbox_candidate("MissingPath_1234567890123", None),
            ],
            Vec::new(),
        );

        assert_eq!(report.counts.xbox_candidates, 1);
        assert_eq!(report.total_unique_entries, 1);
        assert_eq!(report.xbox_candidates.len(), 1);
        assert_eq!(
            report.xbox_candidates[0].id,
            GameId::XboxPackageFamilyName("Game_1234567890123".to_owned())
        );
        assert_eq!(report.xbox_candidates[0].executable_path, None);
        assert!(library.games().is_empty());
        assert!(
            report
                .warnings
                .iter()
                .any(|warning| warning.contains("missing installation directory"))
        );
    }
}
