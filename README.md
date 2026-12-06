# Power Mode Switcher

A Windows 11 utility written in Rust that aims to automatically switch power plans based on battery state and running games.

The goal is to provide better battery efficiency during everyday use and maximum performance while gaming.

> **Status:** Under development. The power decision engine and game discovery modules are implemented. Automatic power switching, game selection UI, and persistent game-library management are still planned.

## Features

### Power Management

The planned automatic switching behaviour is:

| System State | Power Plan | Power Mode |
|---|---|---|
| Running on battery | Balanced | Best power efficiency |
| Plugged in, no selected game running | Balanced | Balanced |
| Plugged in, selected game running | Ultimate Performance | Unchanged |

The application is designed to:
- Monitor AC/battery status.
- Detect selected games running in the background.
- Check system state periodically.
- Apply changes only when necessary.
- Retry failed setting operations.

### Game Discovery

The project currently includes discovery modules for:

- **Steam:** Discovers installed games from Steam libraries.
- **Epic Games:** Reads Epic Games Launcher installation manifests.
- **Xbox / Microsoft Store:** Discovers registered AppX/MSIX application candidates.

Discovered Xbox and Microsoft Store applications are candidates, not automatically classified games.

### Planned Features

- Unified game library.
- Game picker with searchable game lists.
- User-selectable games for Ultimate Performance mode.
- Manual game addition from arbitrary folders.
- Persistent game selections.
- Running-game detection.
- Automatic power switching.
- User-friendly interface.

## Technology Stack

- **Language:** Rust
- **Platform:** Windows 11
- **Power Management:** Windows Power APIs
- **Game Discovery:** Steam, Epic Games manifests, PowerShell and AppX package information
- **Serialization:** Serde JSON

## Project Structure

```text
power-mode-switcher/
├── src/
│   ├── main.rs
│   ├── game_library.rs
│   ├── steam_discovery.rs
│   ├── epic_discovery.rs
│   └── xbox_discovery.rs
├── Cargo.toml
├── Cargo.lock
└── README.md
```

## Requirements

- Windows 11
- Rust toolchain
- Cargo
- Visual Studio Build Tools with the MSVC C++ toolchain

## Build and Run

Clone the repository:

```powershell
git clone https://github.com/adityapratap1409/power-mode-switcher.git
cd power-mode-switcher
```

Build:

```powershell
cargo build
```

Run tests:

```powershell
cargo test
```

Run:

```powershell
cargo run
```

## Development

The project is being developed incrementally, with an emphasis on:

- Keeping power-management logic separate from game discovery.
- Testing decision-making independently of Windows power APIs.
- Handling discovery failures gracefully.
- Avoiding unnecessary background work.
- Letting users explicitly choose which games affect power behaviour.

## Disclaimer

This project is a work in progress. Automatic power switching and the complete game-management interface are not yet implemented.

## License

No license has been selected yet.