use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::game_library::{GameEntry, GameId, GameSource};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub games: Vec<GameEntry>,
    pub warnings: Vec<String>,
}

const PROGRAMDATA_NOT_SET_WARNING: &str = "PROGRAMDATA is not set; Epic Games Launcher manifests cannot be located (expected under %PROGRAMDATA%\\Epic\\EpicGamesLauncher\\Data\\Manifests)";

struct EpicManifest {
    app_name: String,
    display_name: String,
    installation_dir: PathBuf,
    launch_executable: Option<PathBuf>,
}

pub fn discover_epic_games() -> DiscoveryReport {
    match epic_manifest_directory(std::env::var_os("PROGRAMDATA")) {
        Ok(manifest_directory) => discover_epic_games_in(&manifest_directory),
        Err(warning) => DiscoveryReport {
            games: Vec::new(),
            warnings: vec![warning],
        },
    }
}

pub fn discover_epic_games_in(manifest_directory: &Path) -> DiscoveryReport {
    let entries = match fs::read_dir(manifest_directory) {
        Ok(entries) => entries,
        Err(error) => {
            return DiscoveryReport {
                games: Vec::new(),
                warnings: vec![format!(
                    "Could not read Epic manifest directory {}: {error}",
                    manifest_directory.display()
                )],
            };
        }
    };

    let mut directory_entries = Vec::new();
    let mut warnings = Vec::new();

    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                warnings.push(format!(
                    "Could not read an entry in Epic manifest directory {}: {error}",
                    manifest_directory.display()
                ));
                continue;
            }
        };
        directory_entries.push(entry);
    }

    directory_entries.sort_by_key(|entry| entry.file_name());
    let mut games = BTreeMap::<String, GameEntry>::new();

    for entry in directory_entries {
        let file_type = match entry.file_type() {
            Ok(file_type) => file_type,
            Err(error) => {
                warnings.push(format!(
                    "Could not inspect Epic manifest entry {}: {error}",
                    entry.path().display()
                ));
                continue;
            }
        };
        let path = entry.path();
        if !file_type.is_file() || !has_item_extension(&path) {
            continue;
        }

        let contents = match fs::read_to_string(&path) {
            Ok(contents) => contents,
            Err(error) => {
                warnings.push(format!(
                    "Could not read Epic manifest {}: {error}",
                    path.display()
                ));
                continue;
            }
        };
        let manifest = match parse_epic_manifest(&contents) {
            Ok(Some(manifest)) => manifest,
            Ok(None) => continue,
            Err(error) => {
                warnings.push(format!(
                    "Could not parse Epic manifest {}: {error}",
                    path.display()
                ));
                continue;
            }
        };
        let executable_path =
            match resolve_executable_path(&manifest.installation_dir, manifest.launch_executable) {
                Ok(path) => path,
                Err(error) => {
                    warnings.push(format!(
                        "Could not verify an executable for Epic app {}: {error}",
                        manifest.app_name
                    ));
                    None
                }
            };
        let app_name = manifest.app_name;
        let game = GameEntry {
            id: GameId::EpicAppId(app_name.clone()),
            name: manifest.display_name,
            installation_dir: manifest.installation_dir,
            executable_path,
            source: GameSource::Epic,
        };
        let dedupe_key = app_name.to_lowercase();

        match games.get_mut(&dedupe_key) {
            Some(existing) if existing.executable_path.is_none() => {
                existing.installation_dir = game.installation_dir;
                existing.executable_path = game.executable_path;
            }
            Some(_) => {}
            None => {
                games.insert(dedupe_key, game);
            }
        }
    }

    warnings.sort_unstable();
    DiscoveryReport {
        games: games.into_values().collect(),
        warnings,
    }
}

fn epic_manifest_directory(program_data: Option<OsString>) -> Result<PathBuf, String> {
    let program_data = program_data.ok_or_else(|| PROGRAMDATA_NOT_SET_WARNING.to_owned())?;
    Ok(PathBuf::from(program_data)
        .join("Epic")
        .join("EpicGamesLauncher")
        .join("Data")
        .join("Manifests"))
}

fn parse_epic_manifest(contents: &str) -> Result<Option<EpicManifest>, String> {
    let value: Value =
        serde_json::from_str(contents).map_err(|error| format!("invalid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "manifest root must be a JSON object".to_owned())?;

    if object.get("bIsApplication").and_then(Value::as_bool) == Some(false)
        || object.get("bIsIncompleteInstall").and_then(Value::as_bool) == Some(true)
    {
        return Ok(None);
    }

    let app_name = required_string(object, "AppName")?;
    let installation_dir = required_string(object, "InstallLocation")?;
    let display_name = optional_string(object, "DisplayName")
        .filter(|name| !name.is_empty())
        .unwrap_or(app_name);
    let launch_executable = optional_string(object, "LaunchExecutable")
        .filter(|executable| !executable.is_empty())
        .map(PathBuf::from);

    Ok(Some(EpicManifest {
        app_name: app_name.to_owned(),
        display_name: display_name.to_owned(),
        installation_dir: PathBuf::from(installation_dir),
        launch_executable,
    }))
}

fn required_string<'a>(
    object: &'a serde_json::Map<String, Value>,
    field: &str,
) -> Result<&'a str, String> {
    optional_string(object, field)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| format!("missing or empty {field}"))
}

fn optional_string<'a>(object: &'a serde_json::Map<String, Value>, field: &str) -> Option<&'a str> {
    object.get(field).and_then(Value::as_str).map(str::trim)
}

fn resolve_executable_path(
    installation_dir: &Path,
    launch_executable: Option<PathBuf>,
) -> io::Result<Option<PathBuf>> {
    let Some(launch_executable) = launch_executable else {
        return Ok(None);
    };
    let candidate = if launch_executable.is_absolute() {
        launch_executable
    } else {
        installation_dir.join(launch_executable)
    };

    match fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_file() && has_exe_extension(&candidate) => Ok(Some(candidate)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn has_item_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("item"))
}

fn has_exe_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use serde_json::{Value, json};

    use crate::game_library::{GameId, GameSource};

    use super::{
        DiscoveryReport, PROGRAMDATA_NOT_SET_WARNING, discover_epic_games_in,
        epic_manifest_directory,
    };

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct ManifestFixture {
        directory: PathBuf,
    }

    impl ManifestFixture {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let directory = std::env::temp_dir().join(format!(
                "power-mode-switcher-epic-test-{}-{fixture_id}",
                std::process::id()
            ));
            fs::create_dir_all(&directory).unwrap();
            Self { directory }
        }

        fn write_item(&self, file_name: &str, contents: &str) {
            fs::write(self.directory.join(file_name), contents).unwrap();
        }

        fn write_game(
            &self,
            file_name: &str,
            app_name: &str,
            display_name: &str,
            installation_dir: &Path,
            launch_executable: Option<&str>,
        ) {
            let mut manifest = json!({
                "AppName": app_name,
                "DisplayName": display_name,
                "InstallLocation": installation_dir,
                "CatalogItemId": "catalog-item",
                "CatalogNamespace": "catalog-namespace",
                "bIsApplication": true,
                "bIsIncompleteInstall": false,
            });
            if let Some(launch_executable) = launch_executable {
                manifest["LaunchExecutable"] = Value::String(launch_executable.to_owned());
            }
            self.write_item(file_name, &manifest.to_string());
        }
    }

    impl Drop for ManifestFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.directory);
        }
    }

    #[test]
    fn discovers_games_from_a_configurable_manifest_directory() {
        let fixture = ManifestFixture::new();
        let installation_dir = fixture.directory.join("EpicLibrary").join("Sample Game");
        let executable_path = installation_dir.join("Binaries").join("SampleGame.exe");
        fs::create_dir_all(executable_path.parent().unwrap()).unwrap();
        fs::write(&executable_path, b"fixture").unwrap();
        fixture.write_game(
            "sample.item",
            "SampleGame",
            "Sample Game",
            &installation_dir,
            Some("Binaries/SampleGame.exe"),
        );

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(
            report,
            DiscoveryReport {
                games: vec![crate::game_library::GameEntry {
                    id: GameId::EpicAppId("SampleGame".to_owned()),
                    name: "Sample Game".to_owned(),
                    installation_dir,
                    executable_path: Some(executable_path),
                    source: GameSource::Epic,
                }],
                warnings: Vec::new(),
            }
        );
    }

    #[test]
    fn falls_back_to_app_name_when_display_name_is_missing() {
        let fixture = ManifestFixture::new();
        let manifest = json!({
            "AppName": "FallbackGame",
            "InstallLocation": fixture.directory.join("FallbackGame"),
        });
        fixture.write_item("fallback.item", &manifest.to_string());

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].name, "FallbackGame");
        assert_eq!(report.games[0].executable_path, None);
        assert_eq!(report.warnings, Vec::<String>::new());
    }

    #[test]
    fn skips_malformed_and_incomplete_manifests_without_losing_valid_games() {
        let fixture = ManifestFixture::new();
        let installation_dir = fixture.directory.join("Valid Game");
        fixture.write_game(
            "valid.item",
            "ValidGame",
            "Valid Game",
            &installation_dir,
            None,
        );
        fixture.write_item("malformed.item", "{\"AppName\":");
        let mut incomplete = json!({
            "AppName": "IncompleteGame",
            "DisplayName": "Incomplete Game",
            "InstallLocation": installation_dir,
            "bIsIncompleteInstall": true,
        });
        incomplete["LaunchExecutable"] = Value::String("Game.exe".to_owned());
        fixture.write_item("incomplete.item", &incomplete.to_string());

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games.len(), 1);
        assert_eq!(
            report.games[0].id,
            GameId::EpicAppId("ValidGame".to_owned())
        );
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("malformed.item"));
    }

    #[test]
    fn skips_manifests_missing_required_fields_independently() {
        let fixture = ManifestFixture::new();
        fixture.write_item(
            "missing-app-name.item",
            r#"{"DisplayName":"Missing ID","InstallLocation":"C:\\Games\\MissingId"}"#,
        );
        fixture.write_item(
            "missing-install-location.item",
            r#"{"AppName":"MissingLocation","DisplayName":"Missing Location"}"#,
        );
        fixture.write_game(
            "valid.item",
            "ValidGame",
            "Valid Game",
            &fixture.directory.join("Valid Game"),
            None,
        );

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games.len(), 1);
        assert_eq!(
            report.games[0].id,
            GameId::EpicAppId("ValidGame".to_owned())
        );
        assert_eq!(report.warnings.len(), 2);
    }

    #[test]
    fn accepts_only_existing_exe_launch_targets() {
        let fixture = ManifestFixture::new();
        let installation_dir = fixture.directory.join("Game");
        fs::create_dir_all(&installation_dir).unwrap();
        fs::write(installation_dir.join("readme.txt"), b"fixture").unwrap();
        fixture.write_game(
            "missing.item",
            "MissingExe",
            "Missing Executable",
            &installation_dir,
            Some("Missing.exe"),
        );
        fixture.write_game(
            "wrong-extension.item",
            "TextFile",
            "Text File",
            &installation_dir,
            Some("readme.txt"),
        );

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games.len(), 2);
        assert!(
            report
                .games
                .iter()
                .all(|game| game.executable_path.is_none())
        );
    }

    #[test]
    fn accepts_existing_absolute_executable_path() {
        let fixture = ManifestFixture::new();
        let installation_dir = fixture.directory.join("Game");
        fs::create_dir_all(&installation_dir).unwrap();
        let executable_path = installation_dir.join("Sample.exe");
        fs::write(&executable_path, b"fixture").unwrap();
        fixture.write_game(
            "absolute.item",
            "AbsoluteGame",
            "Absolute Game",
            &installation_dir,
            Some(executable_path.to_str().unwrap()),
        );

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games[0].executable_path, Some(executable_path));
    }

    #[test]
    fn deduplicates_manifests_by_app_name_case_insensitively_and_deterministically() {
        let fixture = ManifestFixture::new();
        let first_install = fixture.directory.join("First");
        let second_install = fixture.directory.join("Second");
        let executable_path = second_install.join("Game.exe");
        fs::create_dir_all(&second_install).unwrap();
        fs::write(&executable_path, b"fixture").unwrap();
        fixture.write_game(
            "z-second.item",
            "sameapp",
            "Same Game",
            &second_install,
            Some("Game.exe"),
        );
        fixture.write_game("a-first.item", "SameApp", "Same Game", &first_install, None);

        let report = discover_epic_games_in(&fixture.directory);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].id, GameId::EpicAppId("SameApp".to_owned()));
        assert_eq!(report.games[0].installation_dir, second_install);
        assert_eq!(report.games[0].executable_path, Some(executable_path));
    }

    #[test]
    fn missing_programdata_returns_an_actionable_warning() {
        assert_eq!(
            epic_manifest_directory(None).unwrap_err(),
            PROGRAMDATA_NOT_SET_WARNING
        );
    }

    #[test]
    fn reports_an_unavailable_manifest_directory() {
        let fixture = ManifestFixture::new();
        let missing_directory = fixture.directory.join("missing");

        let report = discover_epic_games_in(&missing_directory);

        assert!(report.games.is_empty());
        assert_eq!(report.warnings.len(), 1);
    }
}
