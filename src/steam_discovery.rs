use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::game_library::{GameEntry, GameId, GameSource};
use steamlocate::{App, Library, SteamDir};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub games: Vec<GameEntry>,
    pub warnings: Vec<String>,
}

pub fn discover_steam_games() -> DiscoveryReport {
    match steamlocate::locate_all() {
        Ok(steam_dirs) => discover_from_steam_dirs(steam_dirs),
        Err(error) => DiscoveryReport {
            games: Vec::new(),
            warnings: vec![format!("Could not locate Steam installations: {error}")],
        },
    }
}

fn discover_from_steam_dirs(steam_dirs: Vec<SteamDir>) -> DiscoveryReport {
    let mut games = BTreeMap::<u32, GameEntry>::new();
    let mut warnings = Vec::new();

    for steam_dir in steam_dirs {
        match steam_dir.libraries() {
            Ok(libraries) => {
                for library in libraries {
                    match library {
                        Ok(library) => {
                            add_library_games(library, &mut games, &mut warnings);
                        }
                        Err(error) => {
                            warnings.push(format!("Could not read a Steam library: {error}"));
                        }
                    }
                }
            }
            Err(error) => {
                warnings.push(format!(
                    "Could not enumerate libraries in {}: {error}",
                    steam_dir.path().display()
                ));

                match Library::from_dir(steam_dir.path()) {
                    Ok(library) => add_library_games(library, &mut games, &mut warnings),
                    Err(error) => warnings.push(format!(
                        "Could not read the primary Steam library at {}: {error}",
                        steam_dir.path().display()
                    )),
                }
            }
        }
    }

    DiscoveryReport {
        games: games.into_values().collect(),
        warnings,
    }
}

fn add_library_games(
    library: Library,
    games: &mut BTreeMap<u32, GameEntry>,
    warnings: &mut Vec<String>,
) {
    for app in library.apps() {
        let app = match app {
            Ok(app) => app,
            Err(error) => {
                warnings.push(format!("Could not read a Steam app manifest: {error}"));
                continue;
            }
        };

        let installation_dir = library.resolve_app_dir(&app);
        let executable_path = match resolve_executable_path(&app, &installation_dir) {
            Ok(path) => path,
            Err(error) => {
                warnings.push(format!(
                    "Could not verify an executable for Steam app {}: {error}",
                    app.app_id
                ));
                None
            }
        };
        let name = app
            .name
            .as_deref()
            .filter(|name| !name.trim().is_empty())
            .unwrap_or(&app.install_dir)
            .trim()
            .to_owned();
        let name = if name.is_empty() {
            format!("Steam app {}", app.app_id)
        } else {
            name
        };
        let app_id = app.app_id;
        let game = GameEntry {
            id: GameId::SteamAppId(app_id),
            name,
            installation_dir,
            executable_path,
            source: GameSource::Steam,
        };

        match games.get_mut(&app_id) {
            Some(existing) if existing.executable_path.is_none() => {
                existing.installation_dir = game.installation_dir;
                existing.executable_path = game.executable_path;
            }
            Some(_) => {}
            None => {
                games.insert(app_id, game);
            }
        }
    }
}

fn resolve_executable_path(app: &App, installation_dir: &Path) -> io::Result<Option<PathBuf>> {
    let Some(launcher_path) = app.launcher_path.as_deref() else {
        return Ok(None);
    };

    let candidate = if launcher_path.is_absolute() {
        launcher_path.to_owned()
    } else {
        installation_dir.join(launcher_path)
    };

    match fs::metadata(&candidate) {
        Ok(metadata) if metadata.is_file() && has_exe_extension(&candidate) => Ok(Some(candidate)),
        Ok(_) => Ok(None),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error),
    }
}

fn has_exe_extension(path: &Path) -> bool {
    path.extension()
        .and_then(|extension| extension.to_str())
        .is_some_and(|extension| extension.eq_ignore_ascii_case("exe"))
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::io;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};

    use steamlocate::SteamDir;

    use crate::game_library::{GameId, GameSource};

    use super::{GameEntry, discover_from_steam_dirs};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

    struct SteamFixture {
        root: PathBuf,
        libraries: Vec<PathBuf>,
    }

    impl SteamFixture {
        fn new() -> Self {
            let fixture_id = NEXT_FIXTURE_ID.fetch_add(1, Ordering::Relaxed);
            let root = std::env::temp_dir().join(format!(
                "power-mode-switcher-steam-test-{}-{fixture_id}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("steamapps")).unwrap();

            let fixture = Self {
                libraries: vec![root.clone()],
                root,
            };
            fixture.write_library_folders().unwrap();
            fixture
        }

        fn add_library(&mut self, name: &str) -> PathBuf {
            let path = self.root.join(name);
            fs::create_dir_all(path.join("steamapps")).unwrap();
            self.libraries.push(path.clone());
            self.write_library_folders().unwrap();
            path
        }

        fn write_app_manifest(
            &self,
            library: &Path,
            app_id: u32,
            name: &str,
            install_dir: &str,
            launcher_path: Option<&str>,
        ) {
            let launcher_path = launcher_path
                .map(|path| format!("    \"LauncherPath\" \"{path}\"\n"))
                .unwrap_or_default();
            let contents = format!(
                "\"AppState\"\n{{\n    \"appid\" \"{app_id}\"\n    \"name\" \"{name}\"\n    \"installdir\" \"{install_dir}\"\n{launcher_path}}}\n"
            );
            fs::write(
                library
                    .join("steamapps")
                    .join(format!("appmanifest_{app_id}.acf")),
                contents,
            )
            .unwrap();
        }

        fn steam_dir(&self) -> SteamDir {
            SteamDir::from_dir(&self.root).unwrap()
        }

        fn write_library_folders(&self) -> io::Result<()> {
            let mut contents = String::from("\"libraryfolders\"\n{\n");
            for (index, path) in self.libraries.iter().enumerate() {
                let escaped_path = path.to_string_lossy().replace('\\', "\\\\");
                contents.push_str(&format!(
                    "    \"{index}\"\n    {{\n        \"path\" \"{escaped_path}\"\n    }}\n"
                ));
            }
            contents.push_str("}\n");
            fs::write(
                self.root.join("steamapps").join("libraryfolders.vdf"),
                contents,
            )
        }
    }

    impl Drop for SteamFixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn discovers_games_from_multiple_libraries() {
        let mut fixture = SteamFixture::new();
        let second_library = fixture.add_library("secondary-library");
        fixture.write_app_manifest(&fixture.root, 123, "First Game", "First Game", None);
        fixture.write_app_manifest(&second_library, 456, "Second Game", "Second Game", None);

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(
            report.games,
            vec![
                GameEntry {
                    id: GameId::SteamAppId(123),
                    name: "First Game".to_owned(),
                    installation_dir: fixture
                        .root
                        .join("steamapps")
                        .join("common")
                        .join("First Game"),
                    executable_path: None,
                    source: GameSource::Steam,
                },
                GameEntry {
                    id: GameId::SteamAppId(456),
                    name: "Second Game".to_owned(),
                    installation_dir: second_library
                        .join("steamapps")
                        .join("common")
                        .join("Second Game"),
                    executable_path: None,
                    source: GameSource::Steam,
                },
            ]
        );
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn verifies_manifest_executable_when_present() {
        let fixture = SteamFixture::new();
        fixture.write_app_manifest(
            &fixture.root,
            123,
            "Example Game",
            "Example Game",
            Some("ExampleGame.exe"),
        );
        let installation_dir = fixture
            .root
            .join("steamapps")
            .join("common")
            .join("Example Game");
        fs::create_dir_all(&installation_dir).unwrap();
        let executable_path = installation_dir.join("ExampleGame.exe");
        fs::write(&executable_path, b"fixture").unwrap();

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games[0].executable_path, Some(executable_path));
    }

    #[test]
    fn leaves_missing_or_unverified_executable_as_none() {
        let fixture = SteamFixture::new();
        fixture.write_app_manifest(
            &fixture.root,
            123,
            "Missing Game",
            "Missing Game",
            Some("MissingGame.exe"),
        );

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].executable_path, None);
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn skips_malformed_manifests_and_keeps_valid_games() {
        let fixture = SteamFixture::new();
        fixture.write_app_manifest(&fixture.root, 123, "Valid Game", "Valid Game", None);
        fs::write(
            fixture.root.join("steamapps").join("appmanifest_456.acf"),
            "\"AppState\" { \"appid\" \"456\" ",
        )
        .unwrap();

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].id, GameId::SteamAppId(123));
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("appmanifest_456.acf"));
    }

    #[test]
    fn deduplicates_apps_and_keeps_verified_executable() {
        let mut fixture = SteamFixture::new();
        let second_library = fixture.add_library("secondary-library");
        fixture.write_app_manifest(&fixture.root, 123, "Duplicate Game", "Duplicate Game", None);
        fixture.write_app_manifest(
            &second_library,
            123,
            "Duplicate Game",
            "Duplicate Game",
            Some("DuplicateGame.exe"),
        );
        let installation_dir = second_library
            .join("steamapps")
            .join("common")
            .join("Duplicate Game");
        fs::create_dir_all(&installation_dir).unwrap();
        let executable_path = installation_dir.join("DuplicateGame.exe");
        fs::write(&executable_path, b"fixture").unwrap();

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].id, GameId::SteamAppId(123));
        assert_eq!(report.games[0].installation_dir, installation_dir);
        assert_eq!(report.games[0].executable_path, Some(executable_path));
        assert_eq!(report.games[0].source, GameSource::Steam);
    }

    #[test]
    fn skips_inaccessible_library_and_reports_warning() {
        let mut fixture = SteamFixture::new();
        fixture.libraries.push(fixture.root.join("missing-library"));
        fixture.write_library_folders().unwrap();
        fixture.write_app_manifest(&fixture.root, 123, "Primary Game", "Primary Game", None);

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].id, GameId::SteamAppId(123));
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("Steam library"));
    }

    #[test]
    fn falls_back_to_primary_library_if_library_folders_are_malformed() {
        let fixture = SteamFixture::new();
        fixture.write_app_manifest(&fixture.root, 123, "Primary Game", "Primary Game", None);
        fs::write(
            fixture.root.join("steamapps").join("libraryfolders.vdf"),
            "\"libraryfolders\" { \"0\" { ",
        )
        .unwrap();

        let report = discover_from_steam_dirs(vec![fixture.steam_dir()]);

        assert_eq!(report.games.len(), 1);
        assert_eq!(report.games[0].id, GameId::SteamAppId(123));
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("Could not enumerate libraries"));
    }
}
