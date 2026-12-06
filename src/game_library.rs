use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsString;
use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use serde::{Deserialize, Serialize};
#[cfg(windows)]
use std::os::windows::ffi::OsStrExt;
#[cfg(windows)]
use windows_sys::Win32::Storage::FileSystem::{
    MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
};

static NEXT_TEMP_FILE_ID: AtomicU64 = AtomicU64::new(0);

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GameId {
    SteamAppId(u32),
    EpicAppId(String),
    XboxPackageFamilyName(String),
    ManualPath(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum GameSource {
    Steam,
    Epic,
    Xbox,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct GameEntry {
    pub id: GameId,
    pub name: String,
    pub installation_dir: PathBuf,
    pub executable_path: Option<PathBuf>,
    pub source: GameSource,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GameLibrary {
    games: BTreeMap<GameId, GameEntry>,
    selected_game_ids: BTreeSet<GameId>,
}

#[derive(Serialize, Deserialize)]
struct PersistedGameLibrary {
    games: Vec<GameEntry>,
    selected_game_ids: BTreeSet<GameId>,
}

impl GameLibrary {
    pub fn load() -> io::Result<Self> {
        Self::load_from_path(&default_library_path()?)
    }

    pub fn save(&self) -> io::Result<()> {
        self.save_to_path(&default_library_path()?)
    }

    pub fn add_or_update_game(&mut self, game: GameEntry) {
        self.games.insert(game.id.clone(), game);
    }

    pub fn add_manual_game(&mut self, executable_path: &Path) -> io::Result<GameId> {
        self.add_manual_game_with_status(executable_path)
            .map(|(id, _)| id)
    }

    pub(crate) fn add_manual_game_with_status(
        &mut self,
        executable_path: &Path,
    ) -> io::Result<(GameId, bool)> {
        if !has_exe_extension(executable_path) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Manual game path must have an .exe extension: {}",
                    executable_path.display()
                ),
            ));
        }

        let metadata = fs::metadata(executable_path).map_err(|error| {
            path_error(
                "Could not inspect manual game executable",
                executable_path,
                error,
            )
        })?;
        if !metadata.is_file() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Manual game path is not a file: {}",
                    executable_path.display()
                ),
            ));
        }

        let executable_path = fs::canonicalize(executable_path).map_err(|error| {
            path_error(
                "Could not resolve manual game executable",
                executable_path,
                error,
            )
        })?;
        let installation_dir = executable_path.parent().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!(
                    "Manual game executable has no parent directory: {}",
                    executable_path.display()
                ),
            )
        })?;
        let display_name = executable_path
            .file_stem()
            .map(|name| name.to_string_lossy().trim().to_owned())
            .filter(|name| !name.is_empty())
            .ok_or_else(|| {
                io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!(
                        "Could not derive a display name from executable: {}",
                        executable_path.display()
                    ),
                )
            })?;
        let id = GameId::ManualPath(executable_path.clone());
        let is_new_game = !self.games.contains_key(&id);

        self.add_or_update_game(GameEntry {
            id: id.clone(),
            name: display_name,
            installation_dir: installation_dir.to_path_buf(),
            executable_path: Some(executable_path),
            source: GameSource::Manual,
        });

        Ok((id, is_new_game))
    }

    pub fn remove_game(&mut self, id: &GameId) -> Option<GameEntry> {
        self.selected_game_ids.remove(id);
        self.games.remove(id)
    }

    pub fn select_game(&mut self, id: &GameId) -> io::Result<bool> {
        if !self.games.contains_key(id) {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                format!("Cannot select unknown game: {id:?}"),
            ));
        }

        Ok(self.selected_game_ids.insert(id.clone()))
    }

    pub fn deselect_game(&mut self, id: &GameId) -> bool {
        self.selected_game_ids.remove(id)
    }

    pub fn is_selected(&self, id: &GameId) -> bool {
        self.selected_game_ids.contains(id)
    }

    pub fn games(&self) -> Vec<&GameEntry> {
        self.games.values().collect()
    }

    pub fn selected_games(&self) -> Vec<&GameEntry> {
        self.selected_game_ids
            .iter()
            .filter_map(|id| self.games.get(id))
            .collect()
    }

    pub fn selected_game_ids(&self) -> &BTreeSet<GameId> {
        &self.selected_game_ids
    }

    pub(crate) fn load_from_path(path: &Path) -> io::Result<Self> {
        create_parent_directory(path)?;

        let contents = match fs::read(path) {
            Ok(contents) => contents,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return Ok(Self::default());
            }
            Err(error) => return Err(path_error("Could not read game library", path, error)),
        };
        let persisted: PersistedGameLibrary =
            serde_json::from_slice(&contents).map_err(|error| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("Could not parse game library {}: {error}", path.display()),
                )
            })?;

        let mut library = Self::default();
        for game in persisted.games {
            library.add_or_update_game(game);
        }
        let orphaned_selections: Vec<_> = persisted
            .selected_game_ids
            .iter()
            .filter(|id| !library.games.contains_key(*id))
            .collect();
        if !orphaned_selections.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!(
                    "Game library {} contains selections for missing games: {orphaned_selections:?}",
                    path.display()
                ),
            ));
        }
        library.selected_game_ids = persisted.selected_game_ids;
        Ok(library)
    }

    pub(crate) fn save_to_path(&self, path: &Path) -> io::Result<()> {
        create_parent_directory(path)?;
        let persisted = PersistedGameLibrary {
            games: self.games.values().cloned().collect(),
            selected_game_ids: self.selected_game_ids.clone(),
        };
        let contents = serde_json::to_vec_pretty(&persisted).map_err(|error| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                format!("Could not serialize game library: {error}"),
            )
        })?;

        write_atomically(path, &contents)
    }
}

fn default_library_path() -> io::Result<PathBuf> {
    let app_data = std::env::var_os("APPDATA").filter(|path| !path.is_empty());
    let Some(app_data) = app_data else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "APPDATA is not set; cannot locate the game library",
        ));
    };

    Ok(PathBuf::from(app_data)
        .join("PowerModeSwitcher")
        .join("game-library.json"))
}

fn create_parent_directory(path: &Path) -> io::Result<()> {
    if let Some(parent) = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
    {
        fs::create_dir_all(parent).map_err(|error| {
            path_error("Could not create game library directory", parent, error)
        })?;
    }
    Ok(())
}

fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("Game library path has no file name: {}", path.display()),
        )
    })?;

    for _ in 0..32 {
        let temp_id = NEXT_TEMP_FILE_ID.fetch_add(1, Ordering::Relaxed);
        let mut temp_name = OsString::from(".");
        temp_name.push(file_name);
        temp_name.push(format!(".{}-{temp_id}.tmp", std::process::id()));
        let temp_path = parent.join(temp_name);

        let mut file = match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => file,
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(path_error(
                    "Could not create temporary game library",
                    &temp_path,
                    error,
                ));
            }
        };

        let write_result = file.write_all(contents).and_then(|()| file.sync_all());
        drop(file);
        if let Err(error) = write_result {
            let _ = fs::remove_file(&temp_path);
            return Err(path_error(
                "Could not write temporary game library",
                &temp_path,
                error,
            ));
        }

        if let Err(error) = replace_file(&temp_path, path) {
            let _ = fs::remove_file(&temp_path);
            return Err(path_error("Could not replace game library", path, error));
        }

        return Ok(());
    }

    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        format!(
            "Could not create a unique temporary file for game library {}",
            path.display()
        ),
    ))
}

#[cfg(windows)]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    let source: Vec<u16> = source.as_os_str().encode_wide().chain([0]).collect();
    let destination: Vec<u16> = destination.as_os_str().encode_wide().chain([0]).collect();
    let flags = MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH;

    if unsafe { MoveFileExW(source.as_ptr(), destination.as_ptr(), flags) } == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace_file(source: &Path, destination: &Path) -> io::Result<()> {
    fs::rename(source, destination)
}

fn path_error(operation: &str, path: &Path, error: io::Error) -> io::Error {
    io::Error::new(
        error.kind(),
        format!("{operation} {}: {error}", path.display()),
    )
}

fn has_exe_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use super::{GameEntry, GameId, GameLibrary, GameSource};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct TestDirectory {
        path: PathBuf,
    }

    impl TestDirectory {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let path = std::env::temp_dir().join(format!(
                "power-mode-switcher-game-library-test-{}-{fixture_id}",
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

    fn steam_game(id: u32, name: &str) -> GameEntry {
        GameEntry {
            id: GameId::SteamAppId(id),
            name: name.to_owned(),
            installation_dir: PathBuf::from(format!("steam/{name}")),
            executable_path: None,
            source: GameSource::Steam,
        }
    }

    #[test]
    fn game_ids_distinguish_sources_with_the_same_display_name() {
        let steam_game = GameEntry {
            id: GameId::SteamAppId(123),
            name: "Same Game".to_owned(),
            installation_dir: PathBuf::from("steam-library/Same Game"),
            executable_path: None,
            source: GameSource::Steam,
        };
        let manual_game = GameEntry {
            id: GameId::ManualPath(PathBuf::from("custom/SameGame.exe")),
            name: "Same Game".to_owned(),
            installation_dir: PathBuf::from("custom"),
            executable_path: Some(PathBuf::from("custom/SameGame.exe")),
            source: GameSource::Manual,
        };

        assert_eq!(steam_game.name, manual_game.name);
        assert_ne!(steam_game.id, manual_game.id);
        assert_ne!(steam_game, manual_game);
    }

    #[test]
    fn game_id_variants_do_not_collide_for_equal_payloads() {
        assert_ne!(
            GameId::EpicAppId("shared-id".to_owned()),
            GameId::XboxPackageFamilyName("shared-id".to_owned())
        );
    }

    #[test]
    fn selecting_and_deselecting_games_updates_selection_queries() {
        let mut library = GameLibrary::default();
        let game = steam_game(123, "Example");
        let id = game.id.clone();
        library.add_or_update_game(game);

        assert!(library.select_game(&id).unwrap());
        assert!(library.is_selected(&id));
        assert_eq!(library.selected_games().len(), 1);
        assert!(!library.select_game(&id).unwrap());

        assert!(library.deselect_game(&id));
        assert!(!library.is_selected(&id));
        assert!(library.selected_games().is_empty());
        assert!(!library.deselect_game(&id));
    }

    #[test]
    fn cannot_select_a_game_that_is_not_in_the_library() {
        let mut library = GameLibrary::default();

        let error = library.select_game(&GameId::SteamAppId(999)).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::NotFound);
    }

    #[test]
    fn adding_or_updating_a_game_does_not_duplicate_or_clear_selection() {
        let mut library = GameLibrary::default();
        let first = steam_game(123, "Old Name");
        let id = first.id.clone();
        library.add_or_update_game(first);
        library.select_game(&id).unwrap();

        library.add_or_update_game(steam_game(123, "Updated Name"));

        assert_eq!(library.games().len(), 1);
        assert_eq!(library.games()[0].name, "Updated Name");
        assert!(library.is_selected(&id));
    }

    #[test]
    fn removing_a_game_also_removes_its_selection() {
        let mut library = GameLibrary::default();
        let game = steam_game(123, "Example");
        let id = game.id.clone();
        library.add_or_update_game(game);
        library.select_game(&id).unwrap();

        assert!(library.remove_game(&id).is_some());
        assert!(!library.is_selected(&id));
        assert!(library.games().is_empty());
    }

    #[test]
    fn manually_adding_an_executable_uses_its_canonical_path_and_filename() {
        let fixture = TestDirectory::new();
        let executable = fixture.path.join("ExampleGame.EXE");
        fs::write(&executable, b"fixture").unwrap();
        let mut library = GameLibrary::default();

        let id = library.add_manual_game(&executable).unwrap();
        let canonical_path = fs::canonicalize(&executable).unwrap();

        assert_eq!(id, GameId::ManualPath(canonical_path.clone()));
        assert_eq!(library.games().len(), 1);
        assert_eq!(library.games()[0].name, "ExampleGame");
        assert_eq!(
            library.games()[0].installation_dir,
            canonical_path.parent().unwrap()
        );
        assert_eq!(library.games()[0].executable_path, Some(canonical_path));
        assert_eq!(library.games()[0].source, GameSource::Manual);
    }

    #[test]
    fn manual_executable_validation_rejects_non_exe_missing_and_non_file_paths() {
        let fixture = TestDirectory::new();
        let text_file = fixture.path.join("Notes.txt");
        let missing_executable = fixture.path.join("Missing.exe");
        let directory_named_exe = fixture.path.join("Folder.exe");
        fs::write(&text_file, b"fixture").unwrap();
        fs::create_dir(&directory_named_exe).unwrap();
        let mut library = GameLibrary::default();

        assert_eq!(
            library.add_manual_game(&text_file).unwrap_err().kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert_eq!(
            library
                .add_manual_game(&missing_executable)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::NotFound
        );
        assert_eq!(
            library
                .add_manual_game(&directory_named_exe)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::InvalidInput
        );
        assert!(library.games().is_empty());
    }

    #[test]
    fn manually_adding_the_same_executable_does_not_create_duplicates() {
        let fixture = TestDirectory::new();
        let executable = fixture.path.join("ExampleGame.exe");
        fs::write(&executable, b"fixture").unwrap();
        let mut library = GameLibrary::default();

        let first_id = library.add_manual_game(&executable).unwrap();
        let second_id = library.add_manual_game(&executable).unwrap();

        assert_eq!(first_id, second_id);
        assert_eq!(library.games().len(), 1);
    }

    #[test]
    fn persistence_round_trip_preserves_games_and_selections() {
        let fixture = TestDirectory::new();
        let path = fixture
            .path
            .join("PowerModeSwitcher")
            .join("game-library.json");
        let mut library = GameLibrary::default();
        let selected_game = steam_game(123, "Selected");
        let selected_id = selected_game.id.clone();
        library.add_or_update_game(selected_game);
        library.add_or_update_game(steam_game(456, "Not Selected"));
        library.select_game(&selected_id).unwrap();

        library.save_to_path(&path).unwrap();
        let loaded = GameLibrary::load_from_path(&path).unwrap();

        assert_eq!(loaded, library);
        assert!(loaded.is_selected(&selected_id));
        assert_eq!(loaded.selected_games().len(), 1);
        assert_eq!(loaded.selected_games()[0].id, selected_id);
    }

    #[test]
    fn saving_over_an_existing_library_file_replaces_it() {
        let fixture = TestDirectory::new();
        let path = fixture.path.join("game-library.json");
        let mut library = GameLibrary::default();

        library.add_or_update_game(steam_game(123, "First"));
        library.save_to_path(&path).unwrap();
        library.add_or_update_game(steam_game(456, "Second"));
        library.save_to_path(&path).unwrap();

        let loaded = GameLibrary::load_from_path(&path).unwrap();
        assert_eq!(loaded.games().len(), 2);
    }

    #[test]
    fn loading_a_missing_file_creates_its_directory_and_returns_an_empty_library() {
        let fixture = TestDirectory::new();
        let path = fixture
            .path
            .join("PowerModeSwitcher")
            .join("game-library.json");

        let library = GameLibrary::load_from_path(&path).unwrap();

        assert_eq!(library, GameLibrary::default());
        assert!(path.parent().unwrap().is_dir());
        assert!(!path.exists());
    }

    #[test]
    fn corrupted_json_returns_an_error_instead_of_an_empty_library() {
        let fixture = TestDirectory::new();
        let path = fixture.path.join("game-library.json");
        fs::write(&path, b"{ invalid json").unwrap();

        let error = GameLibrary::load_from_path(&path).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("Could not parse game library"));
        assert!(path.exists());
    }

    #[test]
    fn orphaned_persisted_selection_returns_invalid_data() {
        let fixture = TestDirectory::new();
        let path = fixture.path.join("game-library.json");
        let contents = serde_json::json!({
            "games": [{
                "id": { "SteamAppId": 123 },
                "name": "Existing Game",
                "installation_dir": "C:\\Games\\Existing",
                "executable_path": null,
                "source": "Steam"
            }],
            "selected_game_ids": [{ "SteamAppId": 999 }]
        });
        fs::write(&path, contents.to_string()).unwrap();

        let error = GameLibrary::load_from_path(&path).unwrap_err();

        assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
        assert!(error.to_string().contains("SteamAppId(999)"));
    }
}
