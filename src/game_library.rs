use std::path::PathBuf;

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GameId {
    SteamAppId(u32),
    EpicAppId(String),
    XboxPackageFamilyName(String),
    ManualPath(PathBuf),
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum GameSource {
    Steam,
    Epic,
    Xbox,
    Manual,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GameEntry {
    pub id: GameId,
    pub name: String,
    pub installation_dir: PathBuf,
    pub executable_path: Option<PathBuf>,
    pub source: GameSource,
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use super::{GameEntry, GameId, GameSource};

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
}
