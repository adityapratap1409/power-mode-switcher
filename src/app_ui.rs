use crate::game_application::GamePickerApplication;
use crate::launcher_detection::{KnownLauncher, detect_known_launcher};

const TWO_COLUMN_MIN_WIDTH: f32 = 960.0;
const WIDE_COLUMN_GAP_MIN: f32 = 20.0;
const WIDE_COLUMN_GAP_MAX: f32 = 28.0;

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
}

impl PowerModeSwitcherApp {
    fn new(
        game_picker_application: GamePickerApplication,
        creation_context: &eframe::CreationContext<'_>,
    ) -> Self {
        creation_context
            .egui_ctx
            .set_visuals(eframe::egui::Visuals::dark());

        Self::from_application(game_picker_application)
    }

    fn from_application(game_picker_application: GamePickerApplication) -> Self {
        Self {
            game_picker_application,
            feedback: None,
            xbox_search: String::new(),
            pending_launcher_confirmation: None,
        }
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
                    .show(ui, |ui| show_candidates(ui));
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

#[cfg(test)]
mod tests {
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    use crate::game_application::{GamePickerApplication, add_manual_game_with_save};
    use crate::game_library::{GameEntry, GameId, GameSource};
    use crate::game_manager::GameManagerReport;
    use crate::game_picker::GamePicker;

    use super::{FeedbackKind, PowerModeSwitcherApp, candidate_matches_search};

    static NEXT_FIXTURE_ID: AtomicU64 = AtomicU64::new(0);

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
            )))
        }),
    )
}
