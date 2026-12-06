use std::collections::BTreeMap;
use std::io;
use std::path::PathBuf;
use std::process::Command;

use serde_json::Value;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct XboxAppCandidate {
    pub package_family_name: String,
    pub package_name: String,
    pub display_name: String,
    pub publisher: Option<String>,
    pub publisher_display_name: Option<String>,
    pub package_full_name: Option<String>,
    pub version: Option<String>,
    pub installation_dir: Option<PathBuf>,
    pub executable_path: Option<PathBuf>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct DiscoveryReport {
    pub candidates: Vec<XboxAppCandidate>,
    pub warnings: Vec<String>,
}

const DISCOVERY_SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$utf8 = [System.Text.UTF8Encoding]::new($false)
[Console]::OutputEncoding = $utf8
$OutputEncoding = $utf8

$candidates = [System.Collections.Generic.List[object]]::new()
$warnings = [System.Collections.Generic.List[string]]::new()

try {
    $packages = @(Get-AppxPackage -PackageTypeFilter Main -ErrorAction Stop)
} catch {
    [Console]::Error.WriteLine("Get-AppxPackage failed: " + $_.Exception.Message)
    exit 1
}

foreach ($package in $packages) {
    try {
        $packageName = [string]$package.Name
        $packageFamilyName = [string]$package.PackageFamilyName
        if ([string]::IsNullOrWhiteSpace($packageName) -or
            [string]::IsNullOrWhiteSpace($packageFamilyName)) {
            $warnings.Add("Skipped a package with missing identity fields.")
            continue
        }

        $packageFullName = [string]$package.PackageFullName
        $publisher = [string]$package.Publisher
        $publisherDisplayName = [string]$package.PublisherDisplayName
        $version = [string]$package.Version
        $installationDirectory = [string]$package.InstallLocation
        $displayName = $null

        try {
            $manifest = [xml](Get-AppxPackageManifest -Package $packageFullName -ErrorAction Stop)
            $manifestDisplayName = [string]$manifest.Package.Properties.DisplayName
            if (-not [string]::IsNullOrWhiteSpace($manifestDisplayName) -and
                $manifestDisplayName -notmatch '^ms-resource:') {
                $displayName = $manifestDisplayName.Trim()
            }

            if ([string]::IsNullOrWhiteSpace($displayName)) {
                $visualElements = $manifest.SelectSingleNode("//*[local-name()='VisualElements']")
                if ($null -ne $visualElements) {
                    $applicationDisplayName = $visualElements.GetAttribute('DisplayName')
                    if (-not [string]::IsNullOrWhiteSpace($applicationDisplayName) -and
                        $applicationDisplayName -notmatch '^ms-resource:') {
                        $displayName = $applicationDisplayName.Trim()
                    }
                }
            }
        } catch {
            $warnings.Add("Could not read the manifest for package $packageName`: $($_.Exception.Message)")
        }

        if ([string]::IsNullOrWhiteSpace($displayName)) {
            $displayName = $packageName
        }

        if ([string]::IsNullOrWhiteSpace($publisher)) { $publisher = $null }
        if ([string]::IsNullOrWhiteSpace($publisherDisplayName)) { $publisherDisplayName = $null }
        if ([string]::IsNullOrWhiteSpace($packageFullName)) { $packageFullName = $null }
        if ([string]::IsNullOrWhiteSpace($version)) { $version = $null }
        if ([string]::IsNullOrWhiteSpace($installationDirectory)) { $installationDirectory = $null }

        $candidates.Add([PSCustomObject]@{
            package_family_name = $packageFamilyName
            package_name = $packageName
            display_name = $displayName
            publisher = $publisher
            publisher_display_name = $publisherDisplayName
            package_full_name = $packageFullName
            version = $version
            installation_dir = $installationDirectory
            executable_path = $null
        })
    } catch {
        $warnings.Add("Could not read package metadata: $($_.Exception.Message)")
    }
}

$payload = @{
    candidates = @($candidates.ToArray())
    warnings = @($warnings.ToArray())
}
$json = ConvertTo-Json -InputObject $payload -Depth 4 -Compress
[Console]::Out.WriteLine($json)
"#;

#[derive(Debug)]
struct CommandOutput {
    success: bool,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
}

pub fn discover_xbox_app_candidates() -> DiscoveryReport {
    let output = run_discovery_script();
    report_from_command_result(output)
}

fn run_discovery_script() -> io::Result<CommandOutput> {
    let output = Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            DISCOVERY_SCRIPT,
        ])
        .output()?;

    Ok(CommandOutput {
        success: output.status.success(),
        stdout: output.stdout,
        stderr: output.stderr,
    })
}

fn report_from_command_result(output: io::Result<CommandOutput>) -> DiscoveryReport {
    let output = match output {
        Ok(output) => output,
        Err(error) => {
            return DiscoveryReport {
                candidates: Vec::new(),
                warnings: vec![format!(
                    "Could not launch PowerShell for Xbox app discovery: {error}"
                )],
            };
        }
    };

    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
    if !output.success {
        let warning = if stderr.is_empty() {
            "PowerShell failed to enumerate Xbox and Microsoft Store app candidates.".to_owned()
        } else {
            format!("PowerShell failed to enumerate app candidates: {stderr}")
        };
        return DiscoveryReport {
            candidates: Vec::new(),
            warnings: vec![warning],
        };
    }

    let stdout = String::from_utf8_lossy(&output.stdout);
    let mut report = match parse_discovery_json(&stdout) {
        Ok(report) => report,
        Err(error) => DiscoveryReport {
            candidates: Vec::new(),
            warnings: vec![format!(
                "Could not parse PowerShell app-discovery output as JSON: {error}"
            )],
        },
    };

    if !stderr.is_empty() {
        report
            .warnings
            .push(format!("PowerShell reported diagnostics: {stderr}"));
    }
    report.warnings.sort_unstable();
    report
}

fn parse_discovery_json(json: &str) -> Result<DiscoveryReport, String> {
    let value: Value =
        serde_json::from_str(json).map_err(|error| format!("invalid JSON: {error}"))?;
    let object = value
        .as_object()
        .ok_or_else(|| "JSON root must be an object".to_owned())?;
    let candidate_values = object
        .get("candidates")
        .and_then(Value::as_array)
        .ok_or_else(|| "JSON must contain a candidates array".to_owned())?;

    let mut warnings = parse_warnings(object.get("warnings"));
    let mut candidates = Vec::new();

    for (index, candidate_value) in candidate_values.iter().enumerate() {
        let Some(candidate_object) = candidate_value.as_object() else {
            warnings.push(format!(
                "Skipped candidate {index}: expected a JSON object."
            ));
            continue;
        };

        let Some(package_family_name) = optional_string(candidate_object, "package_family_name")
        else {
            warnings.push(format!(
                "Skipped candidate {index}: missing package family name."
            ));
            continue;
        };
        if !is_valid_package_family_name(&package_family_name) {
            warnings.push(format!(
                "Skipped candidate {index}: invalid package family name."
            ));
            continue;
        }

        let Some(package_name) = optional_string(candidate_object, "package_name") else {
            warnings.push(format!("Skipped candidate {index}: missing package name."));
            continue;
        };
        let display_name = optional_string(candidate_object, "display_name")
            .unwrap_or_else(|| package_name.clone());

        candidates.push(XboxAppCandidate {
            package_family_name,
            package_name,
            display_name,
            publisher: optional_string(candidate_object, "publisher"),
            publisher_display_name: optional_string(candidate_object, "publisher_display_name"),
            package_full_name: optional_string(candidate_object, "package_full_name"),
            version: optional_string(candidate_object, "version"),
            installation_dir: optional_string(candidate_object, "installation_dir")
                .map(PathBuf::from),
            executable_path: None,
        });
    }

    candidates.sort_by(|left, right| {
        left.package_family_name
            .to_ascii_lowercase()
            .cmp(&right.package_family_name.to_ascii_lowercase())
            .then_with(|| left.package_full_name.cmp(&right.package_full_name))
            .then_with(|| left.package_family_name.cmp(&right.package_family_name))
            .then_with(|| left.package_name.cmp(&right.package_name))
            .then_with(|| left.display_name.cmp(&right.display_name))
            .then_with(|| left.installation_dir.cmp(&right.installation_dir))
    });

    let mut unique_candidates = BTreeMap::new();
    for candidate in candidates {
        unique_candidates
            .entry(candidate.package_family_name.to_ascii_lowercase())
            .or_insert(candidate);
    }

    warnings.sort_unstable();
    Ok(DiscoveryReport {
        candidates: unique_candidates.into_values().collect(),
        warnings,
    })
}

fn parse_warnings(value: Option<&Value>) -> Vec<String> {
    match value {
        Some(Value::Array(values)) => values
            .iter()
            .filter_map(Value::as_str)
            .map(str::trim)
            .filter(|warning| !warning.is_empty())
            .map(str::to_owned)
            .collect(),
        Some(_) => vec!["PowerShell returned an invalid warnings field.".to_owned()],
        None => Vec::new(),
    }
}

fn optional_string(object: &serde_json::Map<String, Value>, field: &str) -> Option<String> {
    object
        .get(field)
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_owned)
}

pub(crate) fn is_valid_package_family_name(value: &str) -> bool {
    if value.bytes().filter(|byte| *byte == b'_').count() != 1 {
        return false;
    }

    let Some((package_name, publisher_id)) = value.split_once('_') else {
        return false;
    };

    let package_name_bytes = package_name.as_bytes();
    let package_name_lowercase = package_name.to_ascii_lowercase();
    const RESERVED_NAMES: [&str; 22] = [
        "con", "prn", "aux", "nul", "com1", "com2", "com3", "com4", "com5", "com6", "com7", "com8",
        "com9", "lpt1", "lpt2", "lpt3", "lpt4", "lpt5", "lpt6", "lpt7", "lpt8", "lpt9",
    ];
    let is_reserved = RESERVED_NAMES.iter().any(|reserved| {
        package_name_lowercase == *reserved
            || package_name_lowercase
                .strip_prefix(reserved)
                .is_some_and(|remainder| remainder.starts_with('.'))
    });
    let package_name_is_valid = (3..=50).contains(&package_name_bytes.len())
        && package_name_bytes.last() != Some(&b'.')
        && !is_reserved
        && !package_name_lowercase.starts_with("xn--")
        && !package_name_lowercase.contains(".xn--")
        && package_name_bytes
            .iter()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-'));

    package_name_is_valid
        && publisher_id.len() == 13
        && publisher_id.as_bytes().iter().all(|byte| {
            matches!(
                byte.to_ascii_lowercase(),
                b'a'..=b'h' | b'j'..=b'k' | b'm'..=b'n' | b'p'..=b't' | b'v'..=b'z' | b'0'..=b'9'
            )
        })
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::{
        CommandOutput, is_valid_package_family_name, parse_discovery_json,
        report_from_command_result,
    };

    fn family_name(package_name: &str, publisher_id: &str) -> String {
        format!("{package_name}_{publisher_id}")
    }

    #[test]
    fn accepts_uppercase_and_lowercase_crockford_publisher_ids() {
        assert!(is_valid_package_family_name(&family_name(
            "Example",
            "ABCDEFGHJKMNP"
        )));
        assert!(is_valid_package_family_name(&family_name(
            "Example",
            "abcdefghjkmnp"
        )));
    }

    #[test]
    fn rejects_each_prohibited_crockford_publisher_letter() {
        for prohibited in ['i', 'I', 'l', 'L', 'o', 'O', 'u', 'U'] {
            let mut publisher_id = vec!['A'; 13];
            publisher_id[6] = prohibited;
            let publisher_id: String = publisher_id.into_iter().collect();

            assert!(
                !is_valid_package_family_name(&family_name("Example", &publisher_id)),
                "accepted prohibited publisher character {prohibited}"
            );
        }
    }

    #[test]
    fn rejects_reserved_package_names_and_reserved_name_prefixes() {
        let reserved_names = [
            "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7",
            "COM8", "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
            "con", "PrN",
        ];
        for package_name in reserved_names {
            assert!(
                !is_valid_package_family_name(&family_name(package_name, "1234567890123")),
                "accepted reserved package name {package_name}"
            );
        }

        for package_name in ["CON.txt", "com1.driver", "AUX.data", "lpt9.device"] {
            assert!(
                !is_valid_package_family_name(&family_name(package_name, "1234567890123")),
                "accepted reserved-name prefix {package_name}"
            );
        }

        assert!(is_valid_package_family_name(&family_name(
            "ConsoleApp",
            "1234567890123"
        )));
    }

    #[test]
    fn rejects_xn_dash_prefix_and_occurrences() {
        for package_name in [
            "xn--example",
            "XN--example",
            "Example.xn--label",
            "Example.XN--label",
        ] {
            assert!(
                !is_valid_package_family_name(&family_name(package_name, "1234567890123")),
                "accepted punycode-like package name {package_name}"
            );
        }
    }

    #[test]
    fn accepts_consecutive_periods_in_package_names() {
        assert!(is_valid_package_family_name(&family_name(
            "Example..Game",
            "1234567890123"
        )));
    }

    #[test]
    fn rejects_package_names_ending_with_a_period() {
        assert!(!is_valid_package_family_name(&family_name(
            "Example.",
            "1234567890123"
        )));
    }

    fn candidate_json(
        family_name: &str,
        package_name: &str,
        display_name: Option<&str>,
        package_full_name: Option<&str>,
    ) -> String {
        let display_name = display_name
            .map(|name| format!(r#""display_name":"{name}","#))
            .unwrap_or_default();
        let package_full_name = package_full_name
            .map(|name| format!(r#""package_full_name":"{name}","#))
            .unwrap_or_default();

        format!(
            r#"{{"package_family_name":"{family_name}","package_name":"{package_name}",{display_name}{package_full_name}"publisher":"Example Publisher","publisher_display_name":"Example","version":"1.0.0.0","installation_dir":"C:\\Games\\Example","executable_path":"C:\\Games\\Example\\Game.exe"}}"#
        )
    }

    #[test]
    fn parses_multiple_candidates() {
        let json = format!(
            r#"{{"candidates":[{},{}],"warnings":[]}}"#,
            candidate_json(
                "Alpha_1234567890123",
                "Alpha",
                Some("Alpha Game"),
                Some("Alpha_1.0.0.0_x64__1234567890123")
            ),
            candidate_json(
                "Beta_1234567890123",
                "Beta",
                Some("Beta Game"),
                Some("Beta_1.0.0.0_x64__1234567890123")
            )
        );

        let report = parse_discovery_json(&json).unwrap();

        assert_eq!(report.candidates.len(), 2);
        assert_eq!(report.candidates[0].package_name, "Alpha");
        assert_eq!(report.candidates[1].package_name, "Beta");
        assert!(
            report
                .candidates
                .iter()
                .all(|candidate| candidate.executable_path.is_none())
        );
    }

    #[test]
    fn parses_an_empty_result() {
        let report = parse_discovery_json(r#"{"candidates":[],"warnings":[]}"#).unwrap();

        assert!(report.candidates.is_empty());
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn rejects_malformed_json() {
        assert!(parse_discovery_json(r#"{"candidates":["#).is_err());
    }

    #[test]
    fn handles_missing_optional_fields_and_uses_package_name_as_display_name() {
        let json = r#"{"candidates":[{"package_family_name":"Example_1234567890123","package_name":"Example"}]}"#;

        let report = parse_discovery_json(json).unwrap();
        let candidate = &report.candidates[0];

        assert_eq!(candidate.display_name, "Example");
        assert_eq!(candidate.publisher, None);
        assert_eq!(candidate.publisher_display_name, None);
        assert_eq!(candidate.package_full_name, None);
        assert_eq!(candidate.version, None);
        assert_eq!(candidate.installation_dir, None);
        assert_eq!(candidate.executable_path, None);
    }

    #[test]
    fn skips_candidates_with_missing_or_invalid_identity_fields() {
        let json = r#"{"candidates":[
            {"package_name":"No family"},
            {"package_family_name":"not-a-family","package_name":"Invalid family"},
            {"package_family_name":"Valid_1234567890123","package_name":""},
            {"package_family_name":123,"package_name":"Wrong type"}
        ]}"#;

        let report = parse_discovery_json(json).unwrap();

        assert!(report.candidates.is_empty());
        assert_eq!(report.warnings.len(), 4);
    }

    #[test]
    fn skips_package_family_names_with_whitespace_or_invalid_punctuation() {
        let json = format!(
            r#"{{"candidates":[{},{},{},{}]}}"#,
            candidate_json("Bad Name_1234567890123", "Whitespace", None, None),
            candidate_json("Bad!Name_1234567890123", "Punctuation", None, None),
            candidate_json("Bad_Name_1234567890123", "Extra Separator", None, None),
            candidate_json("Valid-Name_1234567890123", "Valid", None, None)
        );

        let report = parse_discovery_json(&json).unwrap();

        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].package_name, "Valid");
        assert_eq!(report.warnings.len(), 3);
    }

    #[test]
    fn warns_when_json_warnings_field_has_the_wrong_type() {
        let report =
            parse_discovery_json(r#"{"candidates":[],"warnings":"not an array"}"#).unwrap();

        assert!(report.candidates.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("invalid warnings field"));
    }

    #[test]
    fn ignores_incorrect_json_types_for_optional_candidate_fields() {
        let json = r#"{"candidates":[{
            "package_family_name":"Example_1234567890123",
            "package_name":"Example",
            "display_name":42,
            "publisher":[],
            "publisher_display_name":false,
            "package_full_name":{},
            "version":true,
            "installation_dir":17
        }]}"#;

        let report = parse_discovery_json(json).unwrap();
        let candidate = &report.candidates[0];

        assert_eq!(candidate.display_name, "Example");
        assert_eq!(candidate.publisher, None);
        assert_eq!(candidate.publisher_display_name, None);
        assert_eq!(candidate.package_full_name, None);
        assert_eq!(candidate.version, None);
        assert_eq!(candidate.installation_dir, None);
        assert!(report.warnings.is_empty());
    }

    #[test]
    fn deduplicates_package_family_names_case_insensitively() {
        let json = format!(
            r#"{{"candidates":[{},{}],"warnings":[]}}"#,
            candidate_json(
                "Example_1234567890123",
                "Example",
                Some("Later Version"),
                Some("Example_2.0.0.0_x64__1234567890123")
            ),
            candidate_json(
                "example_1234567890123",
                "Example",
                Some("Earlier Version"),
                Some("Example_1.0.0.0_x64__1234567890123")
            )
        );

        let report = parse_discovery_json(&json).unwrap();

        assert_eq!(report.candidates.len(), 1);
        assert_eq!(report.candidates[0].display_name, "Earlier Version");
    }

    #[test]
    fn candidate_order_is_deterministic() {
        let alpha = candidate_json(
            "Alpha_1234567890123",
            "Alpha",
            Some("Alpha"),
            Some("Alpha_1.0.0.0_x64__1234567890123"),
        );
        let zulu = candidate_json(
            "Zulu_1234567890123",
            "Zulu",
            Some("Zulu"),
            Some("Zulu_1.0.0.0_x64__1234567890123"),
        );
        let forward = format!(r#"{{"candidates":[{zulu},{alpha}]}}"#);
        let reverse = format!(r#"{{"candidates":[{alpha},{zulu}]}}"#);

        let first = parse_discovery_json(&forward).unwrap();
        let second = parse_discovery_json(&reverse).unwrap();

        assert_eq!(first, second);
        assert_eq!(first.candidates[0].package_name, "Alpha");
        assert_eq!(first.candidates[1].package_name, "Zulu");
    }

    #[test]
    fn reports_power_shell_launch_failure() {
        let report = report_from_command_result(Err(io::Error::new(
            io::ErrorKind::NotFound,
            "powershell.exe",
        )));

        assert!(report.candidates.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("Could not launch PowerShell"));
    }

    #[test]
    fn reports_power_shell_execution_failure() {
        let report = report_from_command_result(Ok(CommandOutput {
            success: false,
            stdout: b"not JSON".to_vec(),
            stderr: b"Get-AppxPackage failed".to_vec(),
        }));

        assert!(report.candidates.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("Get-AppxPackage failed"));
    }

    #[test]
    fn keeps_stderr_diagnostics_out_of_json_parsing() {
        let report = report_from_command_result(Ok(CommandOutput {
            success: true,
            stdout: br#"{"candidates":[],"warnings":[]}"#.to_vec(),
            stderr: b"PowerShell diagnostic".to_vec(),
        }));

        assert!(report.candidates.is_empty());
        assert_eq!(report.warnings.len(), 1);
        assert!(report.warnings[0].contains("PowerShell diagnostic"));
    }
}
