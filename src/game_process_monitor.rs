use std::io;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui::Context;

use crate::game_library::{GameEntry, GameId};
use crate::process_detection::{enumerate_running_processes, match_running_games};

const SCAN_INTERVAL: Duration = Duration::from_secs(5);

enum Command {
    UpdateSelection {
        revision: u64,
        selected_games: Vec<GameEntry>,
    },
    Shutdown,
}

pub(crate) struct ProcessScanResult {
    pub(crate) selection_revision: u64,
    pub(crate) outcome: io::Result<Vec<GameId>>,
}

pub(crate) struct GameProcessMonitor {
    command_sender: Option<Sender<Command>>,
    result_receiver: Receiver<ProcessScanResult>,
    worker: Option<JoinHandle<()>>,
    selection_revision: u64,
}

impl GameProcessMonitor {
    pub(crate) fn start(selected_games: Vec<GameEntry>, egui_context: Context) -> io::Result<Self> {
        Self::start_with_scanner(selected_games, egui_context, |selected_games| {
            let processes = enumerate_running_processes()?;
            Ok(match_running_games(selected_games, &processes))
        })
    }

    fn start_with_scanner(
        selected_games: Vec<GameEntry>,
        egui_context: Context,
        scanner: impl Fn(&[GameEntry]) -> io::Result<Vec<GameId>> + Send + 'static,
    ) -> io::Result<Self> {
        let (command_sender, command_receiver) = mpsc::channel();
        let (result_sender, result_receiver) = mpsc::channel();
        let worker = thread::Builder::new()
            .name("game-process-monitor".to_owned())
            .spawn(move || {
                run_worker(
                    selected_games,
                    command_receiver,
                    result_sender,
                    egui_context,
                    scanner,
                );
            })?;

        Ok(Self {
            command_sender: Some(command_sender),
            result_receiver,
            worker: Some(worker),
            selection_revision: 0,
        })
    }

    pub(crate) fn update_selection(&mut self, selected_games: Vec<GameEntry>) -> io::Result<u64> {
        let revision = self
            .selection_revision
            .checked_add(1)
            .ok_or_else(|| io::Error::other("Game selection revision overflowed"))?;

        let sender = self.command_sender.as_ref().ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::BrokenPipe,
                "Game process monitor is shut down",
            )
        })?;
        sender
            .send(Command::UpdateSelection {
                revision,
                selected_games,
            })
            .map_err(|_| {
                io::Error::new(
                    io::ErrorKind::BrokenPipe,
                    "Game process monitor worker has stopped",
                )
            })?;

        self.selection_revision = revision;
        Ok(revision)
    }

    pub(crate) fn selection_revision(&self) -> u64 {
        self.selection_revision
    }

    pub(crate) fn try_recv(&self) -> Result<ProcessScanResult, TryRecvError> {
        self.result_receiver.try_recv()
    }

    pub(crate) fn shutdown(&mut self) {
        if let Some(sender) = self.command_sender.take() {
            let _ = sender.send(Command::Shutdown);
        }

        if let Some(worker) = self.worker.take()
            && worker.join().is_err()
        {
            eprintln!("Game process monitor worker panicked during shutdown.");
        }
    }
}

impl Drop for GameProcessMonitor {
    fn drop(&mut self) {
        self.shutdown();
    }
}

fn run_worker(
    mut selected_games: Vec<GameEntry>,
    command_receiver: Receiver<Command>,
    result_sender: Sender<ProcessScanResult>,
    egui_context: Context,
    scanner: impl Fn(&[GameEntry]) -> io::Result<Vec<GameId>>,
) {
    let mut revision = 0;
    if !scan_and_publish(
        &selected_games,
        revision,
        &result_sender,
        &egui_context,
        &scanner,
    ) {
        return;
    }

    loop {
        match command_receiver.recv_timeout(SCAN_INTERVAL) {
            Ok(Command::Shutdown) | Err(RecvTimeoutError::Disconnected) => return,
            Err(RecvTimeoutError::Timeout) => {
                if !scan_and_publish(
                    &selected_games,
                    revision,
                    &result_sender,
                    &egui_context,
                    &scanner,
                ) {
                    return;
                }
            }
            Ok(Command::UpdateSelection {
                revision: next_revision,
                selected_games: next_selected_games,
            }) => {
                revision = next_revision;
                selected_games = next_selected_games;

                loop {
                    match command_receiver.try_recv() {
                        Ok(Command::UpdateSelection {
                            revision: next_revision,
                            selected_games: next_selected_games,
                        }) => {
                            revision = next_revision;
                            selected_games = next_selected_games;
                        }
                        Ok(Command::Shutdown) | Err(TryRecvError::Disconnected) => return,
                        Err(TryRecvError::Empty) => break,
                    }
                }

                if !scan_and_publish(
                    &selected_games,
                    revision,
                    &result_sender,
                    &egui_context,
                    &scanner,
                ) {
                    return;
                }
            }
        }
    }
}

fn scan_and_publish(
    selected_games: &[GameEntry],
    revision: u64,
    result_sender: &Sender<ProcessScanResult>,
    egui_context: &Context,
    scanner: &impl Fn(&[GameEntry]) -> io::Result<Vec<GameId>>,
) -> bool {
    let outcome = scanner(selected_games);
    if result_sender
        .send(ProcessScanResult {
            selection_revision: revision,
            outcome,
        })
        .is_err()
    {
        return false;
    }

    egui_context.request_repaint();
    true
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::path::PathBuf;
    use std::time::Duration;

    use eframe::egui::Context;

    use crate::game_library::{GameEntry, GameId, GameSource};

    use super::GameProcessMonitor;

    fn game(id: GameId) -> GameEntry {
        GameEntry {
            id,
            name: "Example".to_owned(),
            installation_dir: PathBuf::from(r"C:\Games\Example"),
            executable_path: Some(PathBuf::from(r"C:\Games\Example\Example.exe")),
            source: GameSource::Manual,
        }
    }

    #[test]
    fn scans_immediately_and_rescans_updated_selection_with_a_new_revision() {
        let initial_game = game(GameId::SteamAppId(10));
        let updated_game = game(GameId::SteamAppId(20));
        let mut monitor = GameProcessMonitor::start_with_scanner(
            vec![initial_game.clone()],
            Context::default(),
            |games| Ok(games.iter().map(|game| game.id.clone()).collect()),
        )
        .unwrap();

        let initial_result = monitor
            .result_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(initial_result.selection_revision, 0);
        assert_eq!(
            initial_result.outcome.unwrap(),
            vec![initial_game.id.clone()]
        );

        let revision = monitor
            .update_selection(vec![updated_game.clone()])
            .unwrap();
        let updated_result = monitor
            .result_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();
        assert_eq!(updated_result.selection_revision, revision);
        assert_eq!(updated_result.outcome.unwrap(), vec![updated_game.id]);

        monitor.shutdown();
    }

    #[test]
    fn preserves_scan_errors_in_the_result() {
        let mut monitor =
            GameProcessMonitor::start_with_scanner(Vec::new(), Context::default(), |_| {
                Err(io::Error::other("snapshot failed"))
            })
            .unwrap();

        let result = monitor
            .result_receiver
            .recv_timeout(Duration::from_secs(2))
            .unwrap();

        assert_eq!(result.selection_revision, 0);
        assert_eq!(result.outcome.unwrap_err().to_string(), "snapshot failed");
        monitor.shutdown();
    }

    #[test]
    fn updating_selection_after_shutdown_does_not_change_the_revision() {
        let mut monitor =
            GameProcessMonitor::start_with_scanner(Vec::new(), Context::default(), |_| {
                Ok(Vec::new())
            })
            .unwrap();
        monitor.shutdown();

        let error = monitor
            .update_selection(vec![game(GameId::SteamAppId(10))])
            .unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::BrokenPipe);
        assert_eq!(monitor.selection_revision(), 0);
    }
}
