use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::game_library::{GameEntry, GameId};

#[cfg(windows)]
mod windows {
    use std::ffi::OsString;
    use std::io;
    use std::os::windows::ffi::OsStringExt;

    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_NO_MORE_FILES, HANDLE, INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };

    use super::ProcessRecord;

    const PROCESS_IMAGE_PATH_CAPACITY: usize = 32_768;

    struct OwnedHandle(HANDLE);

    impl Drop for OwnedHandle {
        fn drop(&mut self) {
            unsafe {
                CloseHandle(self.0);
            }
        }
    }

    /// Enumerates the process snapshot. Processes that cannot be opened or queried are retained
    /// with `executable_path: None`; snapshot creation or iteration failures are returned.
    pub fn enumerate_running_processes() -> io::Result<Vec<ProcessRecord>> {
        let snapshot = unsafe { CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0) };
        if snapshot == INVALID_HANDLE_VALUE {
            return Err(last_os_error("Could not create process snapshot"));
        }
        let snapshot = OwnedHandle(snapshot);
        let mut entry = PROCESSENTRY32W {
            dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
            ..Default::default()
        };
        let mut processes = Vec::new();

        if unsafe { Process32FirstW(snapshot.0, &mut entry) } == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                return Ok(processes);
            }
            return Err(with_context(
                "Could not read first process snapshot entry",
                error,
            ));
        }

        loop {
            processes.push(ProcessRecord {
                process_id: entry.th32ProcessID,
                executable_path: query_process_executable_path(entry.th32ProcessID),
            });

            if unsafe { Process32NextW(snapshot.0, &mut entry) } == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(with_context(
                    "Could not read next process snapshot entry",
                    error,
                ));
            }
        }

        Ok(processes)
    }

    fn query_process_executable_path(process_id: u32) -> Option<std::path::PathBuf> {
        let process = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, process_id) };
        if process.is_null() {
            return None;
        }
        let process = OwnedHandle(process);

        let mut path_buffer = vec![0_u16; PROCESS_IMAGE_PATH_CAPACITY];
        let mut path_length = path_buffer.len() as u32;
        if unsafe {
            QueryFullProcessImageNameW(process.0, 0, path_buffer.as_mut_ptr(), &mut path_length)
        } == 0
            || path_length == 0
        {
            return None;
        }

        path_buffer.truncate(path_length as usize);
        Some(std::path::PathBuf::from(OsString::from_wide(&path_buffer)))
    }

    fn last_os_error(context: &str) -> io::Error {
        with_context(context, io::Error::last_os_error())
    }

    fn with_context(context: &str, error: io::Error) -> io::Error {
        io::Error::new(error.kind(), format!("{context}: {error}"))
    }
}

#[cfg(windows)]
pub fn enumerate_running_processes() -> std::io::Result<Vec<ProcessRecord>> {
    windows::enumerate_running_processes()
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ProcessRecord {
    pub process_id: u32,
    pub executable_path: Option<PathBuf>,
}

/// Matches selected games to processes by exact normalized executable-path equality.
///
/// `selected_games` must contain only games currently selected by the user. The returned IDs
/// are unique, even when multiple processes match the same game executable.
pub fn match_running_games(
    selected_games: &[GameEntry],
    processes: &[ProcessRecord],
) -> Vec<GameId> {
    let process_paths: HashSet<_> = processes
        .iter()
        .filter_map(|process| process.executable_path.as_deref())
        .map(normalize_windows_path)
        .collect();
    let mut matched_ids = HashSet::new();
    let mut running_games = Vec::new();

    for game in selected_games {
        let Some(executable_path) = game.executable_path.as_deref() else {
            continue;
        };

        if process_paths.contains(&normalize_windows_path(executable_path))
            && matched_ids.insert(game.id.clone())
        {
            running_games.push(game.id.clone());
        }
    }

    running_games
}

fn normalize_windows_path(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\");

    let normalized_prefix = strip_ascii_case_insensitive_prefix(&path, r"\\?\UNC\")
        .map(|remainder| format!(r"\\{remainder}"))
        .or_else(|| strip_ascii_case_insensitive_prefix(&path, r"\\?\").map(str::to_owned))
        .unwrap_or(path);

    normalized_prefix.to_lowercase()
}

fn strip_ascii_case_insensitive_prefix<'a>(value: &'a str, prefix: &str) -> Option<&'a str> {
    value
        .get(..prefix.len())
        .filter(|start| start.eq_ignore_ascii_case(prefix))
        .map(|_| &value[prefix.len()..])
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use crate::game_library::{GameEntry, GameId, GameSource};

    use super::{ProcessRecord, match_running_games};

    fn game(id: GameId, executable_path: Option<&str>) -> GameEntry {
        GameEntry {
            id,
            name: "Display name is not used for matching".to_owned(),
            installation_dir: PathBuf::from(r"C:\Games"),
            executable_path: executable_path.map(PathBuf::from),
            source: GameSource::Manual,
        }
    }

    fn process(process_id: u32, executable_path: Option<&str>) -> ProcessRecord {
        ProcessRecord {
            process_id,
            executable_path: executable_path.map(PathBuf::from),
        }
    }

    #[test]
    fn matches_an_exact_full_executable_path() {
        let selected = vec![game(
            GameId::SteamAppId(10),
            Some(r"C:\Games\Example\Example.exe"),
        )];
        let processes = vec![process(123, Some(r"C:\Games\Example\Example.exe"))];

        assert_eq!(
            match_running_games(&selected, &processes),
            vec![GameId::SteamAppId(10)]
        );
    }

    #[test]
    fn matches_windows_paths_case_insensitively() {
        let selected = vec![game(
            GameId::EpicAppId("example".to_owned()),
            Some(r"C:\Games\Example\Game.exe"),
        )];
        let processes = vec![process(123, Some(r"c:\games\EXAMPLE\game.EXE"))];

        assert_eq!(
            match_running_games(&selected, &processes),
            vec![GameId::EpicAppId("example".to_owned())]
        );
    }

    #[test]
    fn matches_extended_length_drive_and_unc_paths_to_normal_paths() {
        let selected = vec![
            game(GameId::SteamAppId(10), Some(r"C:\Games\Example\Game.exe")),
            game(
                GameId::SteamAppId(11),
                Some(r"\\server\share\Example\Game.exe"),
            ),
        ];
        let processes = vec![
            process(123, Some(r"\\?\C:\Games\Example\Game.exe")),
            process(124, Some(r"\\?\UNC\server\share\Example\Game.exe")),
        ];

        assert_eq!(
            match_running_games(&selected, &processes),
            vec![GameId::SteamAppId(10), GameId::SteamAppId(11)]
        );
    }

    #[test]
    fn does_not_match_the_same_executable_name_in_another_directory() {
        let selected = vec![game(
            GameId::SteamAppId(10),
            Some(r"C:\Games\Example\Game.exe"),
        )];
        let processes = vec![process(123, Some(r"C:\Other\Game.exe"))];

        assert!(match_running_games(&selected, &processes).is_empty());
    }

    #[test]
    fn games_not_in_the_selected_input_do_not_count() {
        let selected_game = game(
            GameId::SteamAppId(11),
            Some(r"C:\Games\Selected\Selected.exe"),
        );
        let unselected_game = game(GameId::SteamAppId(10), Some(r"C:\Games\Example\Game.exe"));
        let processes = vec![ProcessRecord {
            process_id: 123,
            executable_path: unselected_game.executable_path.clone(),
        }];
        let selected_games = vec![selected_game];
        let matched_ids = match_running_games(&selected_games, &processes);

        assert!(
            !matched_ids.contains(&unselected_game.id),
            "a running game excluded from selected_games must not be returned"
        );
        assert!(
            matched_ids.is_empty(),
            "the only running executable belongs to the excluded game"
        );
    }

    #[test]
    fn ignores_games_and_processes_without_executable_paths() {
        let selected = vec![
            game(GameId::SteamAppId(10), None),
            game(GameId::SteamAppId(11), Some(r"C:\Games\Example\Game.exe")),
        ];
        let processes = vec![process(123, None)];

        assert!(match_running_games(&selected, &processes).is_empty());
    }

    #[test]
    fn multiple_processes_match_a_game_only_once() {
        let selected = vec![
            game(GameId::SteamAppId(10), Some(r"C:\Games\Example\Game.exe")),
            game(GameId::SteamAppId(10), Some(r"C:\Games\Example\Game.exe")),
        ];
        let processes = vec![
            process(123, Some(r"C:\Games\Example\Game.exe")),
            process(124, Some(r"\\?\C:\Games\Example\Game.exe")),
        ];

        assert_eq!(
            match_running_games(&selected, &processes),
            vec![GameId::SteamAppId(10)]
        );
    }

    #[test]
    fn empty_selections_and_process_lists_produce_no_matches() {
        let selected = vec![game(
            GameId::SteamAppId(10),
            Some(r"C:\Games\Example\Game.exe"),
        )];
        let processes = vec![process(123, Some(r"C:\Games\Example\Game.exe"))];

        assert!(match_running_games(&selected, &[]).is_empty());
        assert!(match_running_games(&[], &processes).is_empty());
    }
}
