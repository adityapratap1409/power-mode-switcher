use std::io;
use std::path::Path;

use crate::game_library::{GameEntry, GameId, GameLibrary};
use crate::game_manager::{self, GameManagerReport};
use crate::game_picker::GamePicker;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamePickerApplication {
    pub picker: GamePicker,
    pub discovery_report: GameManagerReport,
}

impl GamePickerApplication {
    pub fn games(&self) -> Vec<crate::game_picker::GamePickerItem> {
        self.picker.games()
    }

    pub fn selected_games(&self) -> Vec<crate::game_picker::GamePickerItem> {
        self.picker.selected_games()
    }

    #[cfg(windows)]
    pub fn detect_running_selected_games(&self) -> io::Result<Vec<GameId>> {
        let selected_games = self.picker.selected_game_entries();
        let processes = crate::process_detection::enumerate_running_processes()?;
        Ok(crate::process_detection::match_running_games(
            &selected_games,
            &processes,
        ))
    }

    pub fn is_game_selected(&self, id: &crate::game_library::GameId) -> bool {
        self.picker.is_selected(id)
    }

    pub fn xbox_candidates(&self) -> &[GameEntry] {
        &self.discovery_report.xbox_candidates
    }

    pub fn warnings(&self) -> &[String] {
        &self.discovery_report.warnings
    }

    pub fn set_game_selected(
        &mut self,
        id: &crate::game_library::GameId,
        selected: bool,
    ) -> io::Result<bool> {
        set_game_selected_with_save(&mut self.picker, id, selected, GamePicker::save)
    }

    pub fn add_xbox_candidate(&mut self, id: &crate::game_library::GameId) -> io::Result<bool> {
        add_xbox_candidate_with_save(
            &mut self.picker,
            &self.discovery_report,
            id,
            GamePicker::save,
        )
    }

    pub fn add_manual_game(&mut self, executable_path: &Path) -> io::Result<bool> {
        add_manual_game_with_save(&mut self.picker, executable_path, GamePicker::save)
    }

    pub fn remove_game(&mut self, id: &crate::game_library::GameId) -> io::Result<bool> {
        remove_game_with_save(&mut self.picker, id, GamePicker::save)
    }
}

fn set_game_selected_with_save(
    picker: &mut GamePicker,
    id: &crate::game_library::GameId,
    selected: bool,
    save: impl FnOnce(&GamePicker) -> io::Result<()>,
) -> io::Result<bool> {
    if !picker.contains_game(id) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Cannot change selection for unknown game: {id:?}"),
        ));
    }

    let was_selected = picker.is_selected(id);
    if was_selected == selected {
        return Ok(false);
    }

    if selected {
        picker.select_game(id)?;
    } else {
        picker.deselect_game(id);
    }

    if let Err(error) = save(picker) {
        let rollback_result = if was_selected {
            picker.select_game(id).map(|_| ())
        } else {
            picker.deselect_game(id);
            Ok(())
        };
        let explanation = match rollback_result {
            Ok(()) => format!("Selection was reverted because saving failed: {error}"),
            Err(rollback_error) => format!(
                "Saving failed: {error}; restoring the previous selection also failed: {rollback_error}"
            ),
        };
        return Err(io::Error::new(error.kind(), explanation));
    }

    Ok(true)
}

fn add_xbox_candidate_with_save(
    picker: &mut GamePicker,
    report: &GameManagerReport,
    id: &crate::game_library::GameId,
    save: impl FnOnce(&GamePicker) -> io::Result<()>,
) -> io::Result<bool> {
    if !picker.add_xbox_candidate(report, id)? {
        return Ok(false);
    }

    if let Err(error) = save(picker) {
        let rollback_result = picker.remove_game(id);
        let explanation = if rollback_result.is_some() {
            format!("Xbox candidate was removed because saving failed: {error}")
        } else {
            format!("Saving failed: {error}; the newly added Xbox candidate could not be removed")
        };
        return Err(io::Error::new(error.kind(), explanation));
    }

    Ok(true)
}

pub(crate) fn add_manual_game_with_save(
    picker: &mut GamePicker,
    executable_path: &Path,
    save: impl FnOnce(&GamePicker) -> io::Result<()>,
) -> io::Result<bool> {
    let (id, is_new_game) = picker.add_manual_game_with_status(executable_path)?;

    if let Err(error) = save(picker) {
        let rollback_message = if is_new_game {
            match picker.remove_game(&id) {
                Some(_) => "The newly added game was removed from memory.".to_owned(),
                None => "The newly added game could not be removed from memory.".to_owned(),
            }
        } else {
            "The existing game was kept in memory.".to_owned()
        };
        return Err(io::Error::new(
            error.kind(),
            format!("Could not save manual game: {error} {rollback_message}"),
        ));
    }

    Ok(is_new_game)
}

fn remove_game_with_save(
    picker: &mut GamePicker,
    id: &crate::game_library::GameId,
    save: impl FnOnce(&GamePicker) -> io::Result<()>,
) -> io::Result<bool> {
    let was_selected = picker.is_selected(id);
    let Some(removed_game) = picker.remove_game(id) else {
        return Ok(false);
    };

    if let Err(error) = save(picker) {
        picker.library_mut().add_or_update_game(removed_game);
        let rollback_message = if was_selected {
            match picker.select_game(id) {
                Ok(_) => "The game and its selection were restored in memory.",
                Err(rollback_error) => {
                    return Err(io::Error::new(
                        error.kind(),
                        format!(
                            "Could not save game removal: {error}; restoring the selection also failed: {rollback_error}"
                        ),
                    ));
                }
            }
        } else {
            "The game was restored in memory."
        };
        return Err(io::Error::new(
            error.kind(),
            format!("Could not save game removal: {error}. {rollback_message}"),
        ));
    }

    Ok(true)
}

pub fn load_and_discover_game_picker() -> io::Result<GamePickerApplication> {
    let picker = GamePicker::load()?;
    run_loaded_picker(picker, game_manager::discover_all_games, GamePicker::save)
}

pub fn load_and_discover_game_picker_from_path(path: &Path) -> io::Result<GamePickerApplication> {
    run_with_discovery(path, game_manager::discover_all_games)
}

fn run_with_discovery(
    path: &Path,
    discover: impl FnOnce(&mut GameLibrary) -> GameManagerReport,
) -> io::Result<GamePickerApplication> {
    let picker = GamePicker::new(GameLibrary::load_from_path(path)?);
    run_loaded_picker(picker, discover, |picker| picker.save_to_path(path))
}

fn run_loaded_picker(
    mut picker: GamePicker,
    discover: impl FnOnce(&mut GameLibrary) -> GameManagerReport,
    save: impl FnOnce(&GamePicker) -> io::Result<()>,
) -> io::Result<GamePickerApplication> {
    let report = discover(picker.library_mut());
    save(&picker)?;

    Ok(GamePickerApplication {
        picker,
        discovery_report: report,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::epic_discovery;
    use crate::game_library::{GameEntry, GameId, GameLibrary, GameSource};
    use crate::game_manager;
    use crate::steam_discovery;
    use crate::xbox_discovery::{self, XboxAppCandidate};

    use super::{
        add_manual_game_with_save, add_xbox_candidate_with_save, remove_game_with_save,
        run_loaded_picker, run_with_discovery, set_game_selected_with_save,
    };
    use crate::game_picker::GamePicker;

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "power-mode-switcher-game-application-test-{}-{fixture_id}",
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

    fn xbox_candidate(installation_dir: PathBuf) -> XboxAppCandidate {
        XboxAppCandidate {
            package_family_name: "StoreGame_1234567890123".to_owned(),
            package_name: "StoreGame".to_owned(),
            display_name: "Store Game".to_owned(),
            publisher: None,
            publisher_display_name: None,
            package_full_name: None,
            version: None,
            installation_dir: Some(installation_dir),
            executable_path: None,
        }
    }

    fn merge_test_results(
        library: &mut GameLibrary,
        steam_games: Vec<GameEntry>,
        epic_games: Vec<GameEntry>,
        xbox_candidates: Vec<XboxAppCandidate>,
        warnings: Vec<String>,
    ) -> game_manager::GameManagerReport {
        game_manager::merge_discoveries(
            library,
            steam_discovery::DiscoveryReport {
                games: steam_games,
                warnings: Vec::new(),
            },
            epic_discovery::DiscoveryReport {
                games: epic_games,
                warnings: Vec::new(),
            },
            xbox_discovery::DiscoveryReport {
                candidates: xbox_candidates,
                warnings,
            },
        )
    }

    fn save_existing_library(path: &std::path::Path, library: &GameLibrary) {
        library.save_to_path(path).unwrap();
    }

    #[test]
    fn existing_manual_games_survive_discovery() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let manual = game(
            GameId::ManualPath(PathBuf::from("custom/Manual.exe")),
            "Manual Game",
            GameSource::Manual,
        );
        let manual_id = manual.id.clone();
        let mut library = GameLibrary::default();
        library.add_or_update_game(manual);
        save_existing_library(&library_path, &library);

        let application = run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                vec![game(
                    GameId::SteamAppId(10),
                    "Steam Game",
                    GameSource::Steam,
                )],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        })
        .unwrap();

        assert!(
            application
                .games()
                .iter()
                .any(|entry| entry.id == manual_id)
        );
        assert_eq!(application.games().len(), 2);
    }

    #[test]
    fn existing_selections_survive_rediscovery() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let selected_id = GameId::SteamAppId(10);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(
            selected_id.clone(),
            "Old Steam Name",
            GameSource::Steam,
        ));
        library.select_game(&selected_id).unwrap();
        save_existing_library(&library_path, &library);

        let application = run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                vec![
                    game(selected_id.clone(), "Updated Steam Name", GameSource::Steam),
                    game(GameId::SteamAppId(11), "New Steam Game", GameSource::Steam),
                ],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        })
        .unwrap();

        assert!(application.picker.is_selected(&selected_id));
        assert_eq!(application.selected_games().len(), 1);
        assert!(!application.picker.is_selected(&GameId::SteamAppId(11)));
    }

    #[test]
    fn steam_and_epic_discoveries_appear_in_the_picker() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");

        let application = run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                vec![game(
                    GameId::SteamAppId(123),
                    "Steam Game",
                    GameSource::Steam,
                )],
                vec![game(
                    GameId::EpicAppId("epic-game".to_owned()),
                    "Epic Game",
                    GameSource::Epic,
                )],
                Vec::new(),
                Vec::new(),
            )
        })
        .unwrap();

        let listed_sources: Vec<_> = application
            .games()
            .into_iter()
            .map(|entry| entry.source)
            .collect();
        assert!(listed_sources.contains(&GameSource::Steam));
        assert!(listed_sources.contains(&GameSource::Epic));
    }

    #[test]
    fn xbox_candidates_remain_separate_until_explicitly_added() {
        let fixture = TestDirectory::new();
        let xbox_installation_dir = fixture.path.join("XboxGame");
        fs::create_dir(&xbox_installation_dir).unwrap();
        let library_path = fixture.path.join("game-library.json");
        let xbox_id = GameId::XboxPackageFamilyName("StoreGame_1234567890123".to_owned());

        let mut application = run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                Vec::new(),
                Vec::new(),
                vec![xbox_candidate(xbox_installation_dir)],
                Vec::new(),
            )
        })
        .unwrap();

        assert_eq!(application.xbox_candidates().len(), 1);
        assert!(!application.games().iter().any(|entry| entry.id == xbox_id));
        application
            .picker
            .add_xbox_candidate(&application.discovery_report, &xbox_id)
            .unwrap();
        assert!(application.games().iter().any(|entry| entry.id == xbox_id));
        assert!(
            !application
                .selected_games()
                .iter()
                .any(|entry| entry.id == xbox_id)
        );
    }

    #[test]
    fn discovery_warnings_are_retained_for_the_ui() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let warnings = vec!["PowerShell unavailable".to_owned()];

        let application = run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                Vec::new(),
                Vec::new(),
                Vec::new(),
                warnings.clone(),
            )
        })
        .unwrap();

        assert_eq!(
            application.warnings(),
            &["Xbox / Microsoft Store discovery: PowerShell unavailable".to_owned()]
        );
    }

    #[test]
    fn persistence_failure_is_reported_without_changing_saved_data() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let selected_id = GameId::SteamAppId(10);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(
            selected_id.clone(),
            "Existing Game",
            GameSource::Steam,
        ));
        library.select_game(&selected_id).unwrap();
        save_existing_library(&library_path, &library);
        let original_contents = fs::read(&library_path).unwrap();
        let picker = GamePicker::new(GameLibrary::load_from_path(&library_path).unwrap());

        let result = run_loaded_picker(
            picker,
            |library| {
                merge_test_results(
                    library,
                    vec![game(GameId::SteamAppId(11), "New Game", GameSource::Steam)],
                    Vec::new(),
                    Vec::new(),
                    Vec::new(),
                )
            },
            |_| {
                Err(io::Error::new(
                    io::ErrorKind::PermissionDenied,
                    "simulated persistence failure",
                ))
            },
        );

        let error = result.unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("simulated persistence failure"));
        assert_eq!(fs::read(&library_path).unwrap(), original_contents);
    }

    #[test]
    fn successful_discovery_is_persisted_for_the_next_load() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");

        run_with_discovery(&library_path, |library| {
            merge_test_results(
                library,
                vec![game(
                    GameId::SteamAppId(123),
                    "Steam Game",
                    GameSource::Steam,
                )],
                Vec::new(),
                Vec::new(),
                Vec::new(),
            )
        })
        .unwrap();

        let reloaded = GameLibrary::load_from_path(&library_path).unwrap();
        assert!(
            reloaded
                .games()
                .iter()
                .any(|entry| entry.id == GameId::SteamAppId(123))
        );
    }

    #[test]
    fn selection_changes_are_saved_and_survive_reload() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let id = GameId::SteamAppId(42);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(id.clone(), "Selected Game", GameSource::Steam));
        let mut picker = GamePicker::new(library);

        assert!(
            set_game_selected_with_save(&mut picker, &id, true, |picker| {
                picker.save_to_path(&library_path)
            })
            .unwrap()
        );
        assert!(
            GameLibrary::load_from_path(&library_path)
                .unwrap()
                .is_selected(&id)
        );

        assert!(
            set_game_selected_with_save(&mut picker, &id, false, |picker| {
                picker.save_to_path(&library_path)
            })
            .unwrap()
        );
        assert!(
            !GameLibrary::load_from_path(&library_path)
                .unwrap()
                .is_selected(&id)
        );
    }

    #[test]
    fn selection_save_failure_restores_previous_in_memory_state() {
        let id = GameId::SteamAppId(42);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(id.clone(), "Selected Game", GameSource::Steam));
        let mut picker = GamePicker::new(library);

        let error = set_game_selected_with_save(&mut picker, &id, true, |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated save failure",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("Selection was reverted"));
        assert!(!picker.is_selected(&id));
    }

    #[test]
    fn removing_a_selected_game_persists_removal_and_clears_selection() {
        let fixture = TestDirectory::new();
        let library_path = fixture.path.join("game-library.json");
        let id = GameId::SteamAppId(42);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(id.clone(), "Selected Game", GameSource::Steam));
        let mut picker = GamePicker::new(library);
        picker.select_game(&id).unwrap();

        assert!(
            remove_game_with_save(&mut picker, &id, |picker| {
                picker.save_to_path(&library_path)
            })
            .unwrap()
        );
        assert!(!picker.contains_game(&id));
        assert!(!picker.is_selected(&id));

        let reloaded = GameLibrary::load_from_path(&library_path).unwrap();
        assert!(reloaded.games().is_empty());
        assert!(reloaded.selected_games().is_empty());
    }

    #[test]
    fn failed_game_removal_save_restores_game_and_selection() {
        let id = GameId::SteamAppId(42);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(id.clone(), "Selected Game", GameSource::Steam));
        let mut picker = GamePicker::new(library);
        picker.select_game(&id).unwrap();

        let error = remove_game_with_save(&mut picker, &id, |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated save failure",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("restored in memory"));
        assert!(picker.contains_game(&id));
        assert!(picker.is_selected(&id));
    }

    #[test]
    fn xbox_candidate_addition_is_saved_unselected_and_deduplicated() {
        let fixture = TestDirectory::new();
        let installation_dir = fixture.path.join("Xbox");
        fs::create_dir(&installation_dir).unwrap();
        let library_path = fixture.path.join("game-library.json");
        let id = GameId::XboxPackageFamilyName("StoreGame_1234567890123".to_owned());
        let report = merge_test_results(
            &mut GameLibrary::default(),
            Vec::new(),
            Vec::new(),
            vec![xbox_candidate(installation_dir)],
            Vec::new(),
        );
        let mut picker = GamePicker::new(GameLibrary::default());

        assert!(
            add_xbox_candidate_with_save(&mut picker, &report, &id, |picker| {
                picker.save_to_path(&library_path)
            })
            .unwrap()
        );
        assert!(picker.contains_game(&id));
        assert!(!picker.is_selected(&id));
        let reloaded = GameLibrary::load_from_path(&library_path).unwrap();
        assert_eq!(reloaded.games().len(), 1);
        assert!(!reloaded.is_selected(&id));

        assert!(
            !add_xbox_candidate_with_save(&mut picker, &report, &id, |_| {
                panic!("duplicate candidate should not trigger another save")
            })
            .unwrap()
        );
        assert_eq!(picker.games().len(), 1);
    }

    #[test]
    fn xbox_candidate_save_failure_removes_new_candidate_from_memory() {
        let fixture = TestDirectory::new();
        let installation_dir = fixture.path.join("Xbox");
        fs::create_dir(&installation_dir).unwrap();
        let id = GameId::XboxPackageFamilyName("StoreGame_1234567890123".to_owned());
        let report = merge_test_results(
            &mut GameLibrary::default(),
            Vec::new(),
            Vec::new(),
            vec![xbox_candidate(installation_dir)],
            Vec::new(),
        );
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = add_xbox_candidate_with_save(&mut picker, &report, &id, |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated save failure",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("removed because saving failed"));
        assert!(!picker.contains_game(&id));
    }

    #[test]
    fn manual_game_addition_saves_uppercase_exe_unselected_and_survives_reload() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("ManualGame.EXE");
        let library_path = fixture.path.join("game-library.json");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut picker = GamePicker::new(GameLibrary::default());

        assert!(
            add_manual_game_with_save(&mut picker, &executable_path, |picker| {
                picker.save_to_path(&library_path)
            })
            .unwrap()
        );

        let id = GameId::ManualPath(fs::canonicalize(&executable_path).unwrap());
        let item = picker
            .games()
            .into_iter()
            .find(|item| item.id == id)
            .unwrap();
        assert_eq!(item.name, "ManualGame");
        assert_eq!(item.source, GameSource::Manual);
        assert_eq!(
            item.installation_dir,
            fs::canonicalize(&fixture.path).unwrap()
        );
        assert!(!item.selected);

        let reloaded = GameLibrary::load_from_path(&library_path).unwrap();
        assert_eq!(reloaded.games().len(), 1);
        assert!(!reloaded.is_selected(&id));
    }

    #[test]
    fn manual_game_addition_rejects_nonexistent_executable() {
        let fixture = TestDirectory::new();
        let mut picker = GamePicker::new(GameLibrary::default());

        let error =
            add_manual_game_with_save(&mut picker, &fixture.path.join("Missing.exe"), |_| {
                panic!("invalid path should not be saved")
            })
            .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::NotFound);
        assert!(picker.games().is_empty());
    }

    #[test]
    fn manual_game_addition_rejects_non_exe_file() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("Readme.txt");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = add_manual_game_with_save(&mut picker, &executable_path, |_| {
            panic!("invalid extension should not be saved")
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains(".exe extension"));
        assert!(picker.games().is_empty());
    }

    #[test]
    fn duplicate_manual_game_is_not_added_twice() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("Duplicate.exe");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut library = GameLibrary::default();
        library.add_manual_game(&executable_path).unwrap();
        let mut picker = GamePicker::new(library);

        assert!(!add_manual_game_with_save(&mut picker, &executable_path, |_| Ok(())).unwrap());
        assert_eq!(picker.games().len(), 1);
    }

    #[test]
    fn manual_game_save_failure_rolls_back_a_new_game() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("Unsaved.exe");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = add_manual_game_with_save(&mut picker, &executable_path, |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated save failure",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("newly added game was removed"));
        assert!(picker.games().is_empty());
    }

    #[test]
    fn duplicate_manual_game_is_preserved_when_saving_fails() {
        let fixture = TestDirectory::new();
        let executable_path = fixture.path.join("Existing.exe");
        fs::write(&executable_path, b"fixture").unwrap();
        let mut library = GameLibrary::default();
        let id = library.add_manual_game(&executable_path).unwrap();
        let mut picker = GamePicker::new(library);

        let error = add_manual_game_with_save(&mut picker, &executable_path, |_| {
            Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "simulated save failure",
            ))
        })
        .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert!(error.to_string().contains("existing game was kept"));
        assert!(picker.contains_game(&id));
        assert_eq!(picker.games().len(), 1);
    }
}
