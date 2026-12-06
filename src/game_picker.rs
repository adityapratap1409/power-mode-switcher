use std::io;
use std::path::{Path, PathBuf};

use crate::game_library::{GameEntry, GameId, GameLibrary, GameSource};
use crate::game_manager::GameManagerReport;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GamePickerItem {
    pub id: GameId,
    pub name: String,
    pub source: GameSource,
    pub installation_dir: PathBuf,
    pub executable_path: Option<PathBuf>,
    pub selected: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GamePicker {
    library: GameLibrary,
}

impl GamePicker {
    pub fn new(library: GameLibrary) -> Self {
        Self { library }
    }

    pub fn load() -> io::Result<Self> {
        Ok(Self::new(GameLibrary::load()?))
    }

    pub fn games(&self) -> Vec<GamePickerItem> {
        self.library
            .games()
            .into_iter()
            .map(|game| self.to_picker_item(game))
            .collect()
    }

    pub fn selected_games(&self) -> Vec<GamePickerItem> {
        self.library
            .selected_games()
            .into_iter()
            .map(|game| self.to_picker_item(game))
            .collect()
    }

    pub fn selected_game_entries(&self) -> Vec<GameEntry> {
        self.library.selected_games().into_iter().cloned().collect()
    }

    pub fn select_game(&mut self, id: &GameId) -> io::Result<bool> {
        self.library.select_game(id)
    }

    pub fn deselect_game(&mut self, id: &GameId) -> bool {
        self.library.deselect_game(id)
    }

    pub fn is_selected(&self, id: &GameId) -> bool {
        self.library.is_selected(id)
    }

    pub fn contains_game(&self, id: &GameId) -> bool {
        self.library.games().iter().any(|game| &game.id == id)
    }

    pub fn add_xbox_candidate(
        &mut self,
        report: &GameManagerReport,
        id: &GameId,
    ) -> io::Result<bool> {
        let candidate = report
            .xbox_candidates
            .iter()
            .find(|candidate| &candidate.id == id)
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Xbox candidate is not present in the discovery report: {id:?}"),
                )
            })?;

        if self.contains_game(id) {
            return Ok(false);
        }

        validate_xbox_candidate(candidate)?;
        self.library.add_or_update_game(candidate.clone());
        Ok(true)
    }

    pub fn add_manual_game(&mut self, executable_path: &Path) -> io::Result<GameId> {
        self.library.add_manual_game(executable_path)
    }

    pub(crate) fn add_manual_game_with_status(
        &mut self,
        executable_path: &Path,
    ) -> io::Result<(GameId, bool)> {
        self.library.add_manual_game_with_status(executable_path)
    }

    pub fn remove_game(&mut self, id: &GameId) -> Option<GameEntry> {
        self.library.remove_game(id)
    }

    pub fn save(&self) -> io::Result<()> {
        self.library.save()
    }

    pub fn reload(&mut self) -> io::Result<()> {
        let library = GameLibrary::load()?;
        self.library = library;
        Ok(())
    }

    pub fn save_to_path(&self, path: &Path) -> io::Result<()> {
        self.library.save_to_path(path)
    }

    pub fn reload_from_path(&mut self, path: &Path) -> io::Result<()> {
        let library = GameLibrary::load_from_path(path)?;
        self.library = library;
        Ok(())
    }

    pub(crate) fn library_mut(&mut self) -> &mut GameLibrary {
        &mut self.library
    }

    fn to_picker_item(&self, game: &GameEntry) -> GamePickerItem {
        GamePickerItem {
            id: game.id.clone(),
            name: game.name.clone(),
            source: game.source.clone(),
            installation_dir: game.installation_dir.clone(),
            executable_path: game.executable_path.clone(),
            selected: self.library.is_selected(&game.id),
        }
    }
}

fn validate_xbox_candidate(candidate: &GameEntry) -> io::Result<()> {
    let GameId::XboxPackageFamilyName(package_family_name) = &candidate.id else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Xbox candidate has a non-Xbox game ID.",
        ));
    };
    if candidate.source != GameSource::Xbox {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Xbox candidate has an unexpected game source.",
        ));
    }
    if !crate::xbox_discovery::is_valid_package_family_name(package_family_name) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Xbox candidate has an invalid or missing package family name.",
        ));
    }
    if candidate.name.trim().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Xbox candidate has a missing display name.",
        ));
    }
    if candidate.installation_dir.as_os_str().is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "Xbox candidate has a missing installation directory.",
        ));
    }
    let metadata = std::fs::metadata(&candidate.installation_dir).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Xbox candidate installation directory {} does not exist or cannot be inspected: {error}",
                candidate.installation_dir.display()
            ),
        )
    })?;
    if !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "Xbox candidate installation path is not a directory: {}",
                candidate.installation_dir.display()
            ),
        ));
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::game_library::{GameEntry, GameId, GameLibrary, GameSource};
    use crate::game_manager::{DiscoveryCounts, GameManagerReport};

    use super::{GamePicker, GamePickerItem};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "power-mode-switcher-game-picker-test-{}-{fixture_id}",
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

    fn xbox_report(candidate: GameEntry) -> GameManagerReport {
        GameManagerReport {
            counts: DiscoveryCounts {
                xbox_candidates: 1,
                ..DiscoveryCounts::default()
            },
            total_unique_entries: 1,
            xbox_candidates: vec![candidate],
            warnings: Vec::new(),
        }
    }

    #[test]
    fn lists_games_in_deterministic_order_with_selection_status() {
        let mut library = GameLibrary::default();
        let later_id = GameId::SteamAppId(20);
        let mut later_game = game(later_id.clone(), "Later Game", GameSource::Steam);
        later_game.executable_path = Some(PathBuf::from("games/Later Game/Later.exe"));
        library.add_or_update_game(later_game);
        library.add_or_update_game(game(
            GameId::SteamAppId(10),
            "Earlier Game",
            GameSource::Steam,
        ));
        library.select_game(&later_id).unwrap();

        let picker = GamePicker::new(library);
        let rows = picker.games();

        assert_eq!(
            rows,
            vec![
                GamePickerItem {
                    id: GameId::SteamAppId(10),
                    name: "Earlier Game".to_owned(),
                    source: GameSource::Steam,
                    installation_dir: PathBuf::from("games/Earlier Game"),
                    executable_path: None,
                    selected: false,
                },
                GamePickerItem {
                    id: later_id.clone(),
                    name: "Later Game".to_owned(),
                    source: GameSource::Steam,
                    installation_dir: PathBuf::from("games/Later Game"),
                    executable_path: Some(PathBuf::from("games/Later Game/Later.exe")),
                    selected: true,
                },
            ]
        );
        assert_eq!(picker.selected_games(), vec![rows[1].clone()]);
    }

    #[test]
    fn selecting_and_deselecting_games_updates_picker_queries() {
        let mut library = GameLibrary::default();
        let id = GameId::SteamAppId(123);
        library.add_or_update_game(game(id.clone(), "Example", GameSource::Steam));
        let mut picker = GamePicker::new(library);

        assert!(picker.select_game(&id).unwrap());
        assert!(picker.is_selected(&id));
        assert_eq!(picker.selected_games().len(), 1);
        assert!(picker.deselect_game(&id));
        assert!(!picker.is_selected(&id));
        assert!(picker.selected_games().is_empty());
    }

    #[test]
    fn selected_game_entries_returns_only_selected_entries() {
        let selected = game(GameId::SteamAppId(123), "Selected", GameSource::Steam);
        let selected_id = selected.id.clone();
        let unselected = game(GameId::SteamAppId(456), "Unselected", GameSource::Steam);
        let mut library = GameLibrary::default();
        library.add_or_update_game(selected.clone());
        library.add_or_update_game(unselected);
        library.select_game(&selected_id).unwrap();
        let picker = GamePicker::new(library);

        assert_eq!(picker.selected_game_entries(), vec![selected]);
    }

    #[test]
    fn selecting_an_unknown_game_returns_not_found() {
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker.select_game(&GameId::SteamAppId(999)).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn explicitly_adding_an_xbox_candidate_does_not_select_it() {
        let fixture = TestDirectory::new();
        let id = GameId::XboxPackageFamilyName("Example_1234567890123".to_owned());
        let candidate = GameEntry {
            id: id.clone(),
            name: "Xbox Candidate".to_owned(),
            installation_dir: fixture.path.clone(),
            executable_path: None,
            source: GameSource::Xbox,
        };
        let report = xbox_report(candidate.clone());
        let mut picker = GamePicker::new(GameLibrary::default());

        picker.add_xbox_candidate(&report, &id).unwrap();

        assert_eq!(picker.games().len(), 1);
        assert_eq!(picker.games()[0].id, id);
        assert!(!picker.is_selected(&candidate.id));
    }

    #[test]
    fn rejects_xbox_candidate_with_nonexistent_installation_directory() {
        let fixture = TestDirectory::new();
        let id = GameId::XboxPackageFamilyName("Missing_1234567890123".to_owned());
        let candidate = GameEntry {
            id: id.clone(),
            name: "Missing Directory".to_owned(),
            installation_dir: fixture.path.join("missing"),
            executable_path: None,
            source: GameSource::Xbox,
        };
        let report = xbox_report(candidate);
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker.add_xbox_candidate(&report, &id).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("does not exist"));
        assert!(picker.games().is_empty());
    }

    #[test]
    fn rejects_xbox_candidate_whose_installation_path_is_a_file() {
        let fixture = TestDirectory::new();
        let installation_path = fixture.path.join("not-a-directory");
        fs::write(&installation_path, b"fixture").unwrap();
        let id = GameId::XboxPackageFamilyName("FilePath_1234567890123".to_owned());
        let candidate = GameEntry {
            id: id.clone(),
            name: "File Path".to_owned(),
            installation_dir: installation_path,
            executable_path: None,
            source: GameSource::Xbox,
        };
        let report = xbox_report(candidate);
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker.add_xbox_candidate(&report, &id).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("not a directory"));
        assert!(picker.games().is_empty());
    }

    #[test]
    fn rejects_invalid_xbox_candidates() {
        let invalid = GameEntry {
            id: GameId::XboxPackageFamilyName("not-a-family-name".to_owned()),
            name: "Invalid Candidate".to_owned(),
            installation_dir: PathBuf::from("WindowsApps/Invalid"),
            executable_path: None,
            source: GameSource::Xbox,
        };
        let report = xbox_report(invalid.clone());
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker.add_xbox_candidate(&report, &invalid.id).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(picker.games().is_empty());
    }

    #[test]
    fn adding_an_unknown_xbox_candidate_returns_not_found() {
        let picker_report = GameManagerReport::default();
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker
            .add_xbox_candidate(
                &picker_report,
                &GameId::XboxPackageFamilyName("Missing_1234567890123".to_owned()),
            )
            .unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn adds_manual_games_using_game_library_validation() {
        let fixture = TestDirectory::new();
        let executable = fixture.path.join("ManualGame.EXE");
        fs::write(&executable, b"fixture").unwrap();
        let mut picker = GamePicker::new(GameLibrary::default());

        let id = picker.add_manual_game(&executable).unwrap();

        assert_eq!(
            id,
            GameId::ManualPath(fs::canonicalize(&executable).unwrap())
        );
        assert_eq!(picker.games().len(), 1);
        assert!(!picker.is_selected(&id));
    }

    #[test]
    fn invalid_manual_paths_return_game_library_errors() {
        let fixture = TestDirectory::new();
        let text_file = fixture.path.join("notes.txt");
        fs::write(&text_file, b"fixture").unwrap();
        let mut picker = GamePicker::new(GameLibrary::default());

        let error = picker.add_manual_game(&text_file).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidInput);
        assert!(error.to_string().contains(".exe extension"));
    }

    #[test]
    fn removing_a_selected_game_also_removes_its_selection() {
        let mut library = GameLibrary::default();
        let id = GameId::SteamAppId(123);
        library.add_or_update_game(game(id.clone(), "Selected Game", GameSource::Steam));
        library.select_game(&id).unwrap();
        let mut picker = GamePicker::new(library);

        assert!(picker.remove_game(&id).is_some());

        assert!(picker.games().is_empty());
        assert!(picker.selected_games().is_empty());
        assert!(!picker.is_selected(&id));
    }

    #[test]
    fn saving_and_reloading_preserves_existing_games_and_selections() {
        let fixture = TestDirectory::new();
        let path = fixture.path.join("game-library.json");
        let mut library = GameLibrary::default();
        let selected_id = GameId::SteamAppId(123);
        library.add_or_update_game(game(
            selected_id.clone(),
            "Selected Game",
            GameSource::Steam,
        ));
        library.add_or_update_game(game(
            GameId::EpicAppId("existing-epic".to_owned()),
            "Existing Epic Game",
            GameSource::Epic,
        ));
        library.select_game(&selected_id).unwrap();
        let picker = GamePicker::new(library);
        picker.save_to_path(&path).unwrap();

        let mut reloaded = GamePicker::new(GameLibrary::default());
        reloaded
            .add_manual_game(&{
                let manual_path = fixture.path.join("Manual.exe");
                fs::write(&manual_path, b"fixture").unwrap();
                manual_path
            })
            .unwrap();
        reloaded.reload_from_path(&path).unwrap();

        assert_eq!(reloaded.games().len(), 2);
        assert!(reloaded.is_selected(&selected_id));
        assert_eq!(reloaded.selected_games().len(), 1);
        assert!(
            reloaded
                .games()
                .iter()
                .any(|entry| entry.id == GameId::EpicAppId("existing-epic".to_owned()))
        );
    }

    #[test]
    fn failed_reload_keeps_the_current_library_intact() {
        let fixture = TestDirectory::new();
        let invalid_path = fixture.path.join("invalid.json");
        fs::write(&invalid_path, b"{").unwrap();
        let id = GameId::SteamAppId(123);
        let mut library = GameLibrary::default();
        library.add_or_update_game(game(id.clone(), "Current Game", GameSource::Steam));
        let mut picker = GamePicker::new(library);

        let error = picker.reload_from_path(&invalid_path).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert_eq!(picker.games().len(), 1);
        assert_eq!(picker.games()[0].id, id);
    }
}
