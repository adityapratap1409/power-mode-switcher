# Power Mode Switcher

A Windows desktop utility written in Rust that aims to automate power-plan and power-mode management based on system power state and selected running games.

The goal is to provide a configurable balance between battery efficiency during everyday use and higher performance when selected games are running.

> **Project Status: Work in Progress (WIP)**
>
> Core modules and application flows are being developed, but the project is not yet considered complete or release-ready. Integration, real-world validation, edge-case handling, and further development are ongoing. The presence of an implementation in the codebase does not guarantee that the complete application works end to end.

## Intended Behaviour

The current power-decision logic is designed around the following behaviour:

| System State | Target Power Plan | Target Power Mode |
|---|---|---|
| Running on battery | Balanced | Best power efficiency |
| Plugged in, no selected game detected | Balanced | Balanced |
| Plugged in, selected game detected | Ultimate Performance | Unchanged |

This table describes the intended decision policy, not a guarantee that the complete workflow has been validated across all Windows configurations.

## Implemented Components

The repository currently contains implementation work in these areas:

- **Desktop Interface:** A graphical application built using `egui` and `eframe`.
- **Power Decision Logic:** Determines target power settings based on AC/battery state and game activity.
- **Power Management:** Includes a backend abstraction, Windows-specific power-setting operations, baseline capture, ownership tracking, and restoration handling.
- **Power Coordination:** Coordinates process-scan results and power decisions.
- **Game Discovery:** Includes discovery support for Steam, Epic Games, and Xbox / Microsoft Store application candidates.
- **Game Library:** Manages game records, selection state, and persistent storage.
- **Process Monitoring:** Background process scanning and matching against selected game entries.
- **Application Flow:** Includes game selection, manual executable addition, persistence, and related UI operations.

These describe implementation areas in the codebase, not a declaration that every component is finished, fully integrated, or verified.

## Game Discovery

The project includes discovery support for:

- **Steam:** Discovers installed games using Steam library information.
- **Epic Games:** Reads Epic Games Launcher installation data.
- **Xbox / Microsoft Store:** Finds registered application candidates using Windows package information.
- **Manual Entries:** Allows executable paths to be added through the application flow.

Xbox and Microsoft Store entries are treated as candidates and are not automatically assumed to be games.

Discovery results may vary depending on launcher configuration, installation paths, Windows package registration, and permissions.

## Technology Stack

- **Language:** Rust (2024 Edition)
- **Desktop UI:** `egui` / `eframe`
- **Windows Integration:** `windows-sys` and Windows power-management APIs
- **Serialization:** Serde and JSON
- **Game Discovery:** Steam library data, Epic Games installation manifests, and Windows AppX/MSIX package information

## Project Structure

| Module | Responsibility |
|---|---|
| `main.rs` | Application entry point |
| `app_ui.rs` | Desktop interface and UI-driven application flow |
| `game_application.rs` | Game picker operations and persistence |
| `game_library.rs` | Game records, IDs, sources, and storage |
| `game_manager.rs` | Aggregates game-discovery results |
| `game_picker.rs` | Game selection and picker state |
| `steam_discovery.rs` | Steam game discovery |
| `epic_discovery.rs` | Epic Games discovery |
| `xbox_discovery.rs` | Xbox / Microsoft Store candidates |
| `process_detection.rs` | Running-process enumeration and game matching |
| `game_process_monitor.rs` | Background process monitoring |
| `power_management.rs` | Power-state reading and decision logic |
| `power_application.rs` | Power-setting application and restoration logic |
| `windows_power_backend.rs` | Windows power-settings backend |
| `power_coordinator.rs` | Coordinates process-scan results and power decisions |
| `launcher_detection.rs` | Detection of known game launchers |

## Requirements

The project targets Windows and uses Windows-specific APIs.

Development requirements:

- Windows development environment
- Rust toolchain with Cargo
- MSVC C++ build tools required by the Rust Windows toolchain

Exact supported Windows versions and runtime prerequisites will be documented as compatibility testing progresses.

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

Run:

```powershell
cargo run
```

Run tests:

```powershell
cargo test
```

These are the standard Cargo development commands. Successful builds, tests, and runtime behaviour should be verified on the target Windows environment before being reported as validated.

## Development Priorities

Current development focuses on completing and validating the full application.

Important areas include:

- Completing integration between game discovery, selection, process monitoring, and power management.
- Validating behaviour across AC and battery transitions.
- Testing game detection against real installations and running processes.
- Verifying power-setting changes and restoration on supported Windows systems.
- Handling API failures, unavailable power plans, permissions, and unexpected shutdown paths.
- Improving reliability and usability before considering a release.

## Project Status

This is an individual work-in-progress project. Features, architecture, and behaviour may change as development continues.

Bug reports and technically useful feedback are welcome.

## License

No license has been selected yet. Until a license is added, do not assume that the repository grants permission to reuse, modify, or redistribute its code.
