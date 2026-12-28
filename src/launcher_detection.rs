use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum KnownLauncher {
    HoYoPlay,
    Netmarble,
}

impl KnownLauncher {
    pub fn display_name(self) -> &'static str {
        match self {
            Self::HoYoPlay => "HoYoPlay",
            Self::Netmarble => "Netmarble",
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct VersionMetadata {
    product_names: Vec<String>,
    file_descriptions: Vec<String>,
}

impl VersionMetadata {
    fn add_translation(&mut self, product_name: Option<String>, file_description: Option<String>) {
        if let Some(product_name) = product_name.filter(|value| !value.trim().is_empty()) {
            self.product_names.push(product_name);
        }
        if let Some(file_description) = file_description.filter(|value| !value.trim().is_empty()) {
            self.file_descriptions.push(file_description);
        }
    }
}

pub fn detect_known_launcher(path: &Path) -> Option<KnownLauncher> {
    let file_name = path.file_name()?.to_str()?;
    detect_from_metadata(file_name, &read_windows_version_metadata(path))
}

fn detect_from_metadata(file_name: &str, metadata: &VersionMetadata) -> Option<KnownLauncher> {
    let file_stem = file_name
        .rsplit_once('.')
        .map_or(file_name, |(stem, _)| stem);
    let normalized_file_name = normalize(file_stem);
    if matches!(
        normalized_file_name.as_str(),
        "hoyoplay" | "hoyoplaylauncher"
    ) {
        return Some(KnownLauncher::HoYoPlay);
    }
    if matches!(
        normalized_file_name.as_str(),
        "netmarblelauncher" | "netmarblegameslauncher"
    ) {
        return Some(KnownLauncher::Netmarble);
    }

    metadata
        .product_names
        .iter()
        .chain(&metadata.file_descriptions)
        .map(String::as_str)
        .find_map(detect_from_version_string)
}

fn detect_from_version_string(value: &str) -> Option<KnownLauncher> {
    let normalized = normalize(value);
    if normalized.contains("hoyoplay") {
        Some(KnownLauncher::HoYoPlay)
    } else if normalized.contains("netmarble") && normalized.contains("launcher") {
        Some(KnownLauncher::Netmarble)
    } else {
        None
    }
}

fn normalize(value: &str) -> String {
    value
        .chars()
        .filter(|character| character.is_ascii_alphanumeric())
        .map(|character| character.to_ascii_lowercase())
        .collect()
}

#[cfg(windows)]
fn read_windows_version_metadata(path: &Path) -> VersionMetadata {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
    };

    let wide_path: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let mut unused_handle = 0;
    let data_size = unsafe { GetFileVersionInfoSizeW(wide_path.as_ptr(), &mut unused_handle) };
    if data_size == 0 {
        return VersionMetadata::default();
    }

    let mut version_data = vec![0_u8; data_size as usize];
    if unsafe {
        GetFileVersionInfoW(
            wide_path.as_ptr(),
            0,
            data_size,
            version_data.as_mut_ptr().cast(),
        )
    } == 0
    {
        return VersionMetadata::default();
    }

    let translation_query: Vec<u16> = r"\VarFileInfo\Translation"
        .encode_utf16()
        .chain([0])
        .collect();
    let mut translation_buffer = std::ptr::null_mut();
    let mut translation_length = 0;
    let has_translation = unsafe {
        VerQueryValueW(
            version_data.as_ptr().cast(),
            translation_query.as_ptr(),
            &mut translation_buffer,
            &mut translation_length,
        )
    } != 0;

    let mut translations = Vec::new();
    if has_translation && !translation_buffer.is_null() && translation_length >= 4 {
        let bytes = unsafe {
            std::slice::from_raw_parts(translation_buffer.cast::<u8>(), translation_length as usize)
        };
        let (translation_chunks, _) = bytes.as_chunks::<4>();
        translations.extend(translation_chunks.iter().map(|pair| {
            (
                u16::from_ne_bytes([pair[0], pair[1]]),
                u16::from_ne_bytes([pair[2], pair[3]]),
            )
        }));
    }
    if translations.is_empty() {
        translations.push((0x0409, 0x04b0));
    }

    let mut metadata = VersionMetadata::default();
    for (language, code_page) in translations {
        let query = |field: &str| {
            let query = format!(r"\StringFileInfo\{language:04x}{code_page:04x}\{field}");
            query_version_string(&version_data, &query)
        };
        metadata.add_translation(query("ProductName"), query("FileDescription"));
    }
    metadata
}

#[cfg(windows)]
fn query_version_string(version_data: &[u8], query: &str) -> Option<String> {
    use windows_sys::Win32::Storage::FileSystem::VerQueryValueW;

    let query: Vec<u16> = query.encode_utf16().chain([0]).collect();
    let mut value_buffer = std::ptr::null_mut();
    let mut value_length = 0;
    let found = unsafe {
        VerQueryValueW(
            version_data.as_ptr().cast(),
            query.as_ptr(),
            &mut value_buffer,
            &mut value_length,
        )
    } != 0;
    if !found || value_buffer.is_null() || value_length == 0 {
        return None;
    }

    let value =
        unsafe { std::slice::from_raw_parts(value_buffer.cast::<u16>(), value_length as usize) };
    Some(
        String::from_utf16_lossy(value)
            .trim_end_matches('\0')
            .to_owned(),
    )
}

#[cfg(not(windows))]
fn read_windows_version_metadata(_path: &Path) -> VersionMetadata {
    VersionMetadata::default()
}

#[cfg(test)]
mod tests {
    use super::{KnownLauncher, VersionMetadata, detect_from_metadata};

    fn metadata(product_names: &[&str], file_descriptions: &[&str]) -> VersionMetadata {
        VersionMetadata {
            product_names: product_names
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            file_descriptions: file_descriptions
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
        }
    }

    #[test]
    fn detects_hoyoplay_launcher_by_filename_or_metadata() {
        assert_eq!(
            detect_from_metadata("HoYoPlay.exe", &VersionMetadata::default()),
            Some(KnownLauncher::HoYoPlay)
        );
        assert_eq!(
            detect_from_metadata("app.exe", &metadata(&["HoYoPlay"], &[])),
            Some(KnownLauncher::HoYoPlay)
        );
    }

    #[test]
    fn detects_netmarble_launcher_by_filename_or_metadata() {
        assert_eq!(
            detect_from_metadata("NetmarbleLauncher.exe", &VersionMetadata::default()),
            Some(KnownLauncher::Netmarble)
        );
        assert_eq!(
            detect_from_metadata("app.exe", &metadata(&[], &["Netmarble Game Launcher"])),
            Some(KnownLauncher::Netmarble)
        );
    }

    #[test]
    fn checks_product_name_and_file_description_independently() {
        assert_eq!(
            detect_from_metadata("app.exe", &metadata(&["HoYoPlay"], &[])),
            Some(KnownLauncher::HoYoPlay)
        );
        assert_eq!(
            detect_from_metadata("app.exe", &metadata(&[], &["Netmarble Launcher"])),
            Some(KnownLauncher::Netmarble)
        );
    }

    #[test]
    fn detects_brand_in_metadata_from_any_translation() {
        let mut metadata = VersionMetadata::default();
        metadata.add_translation(
            Some("Unrelated Product".to_owned()),
            Some("A game executable".to_owned()),
        );
        metadata.add_translation(
            Some("Localized Product".to_owned()),
            Some("HoYoPlay launcher".to_owned()),
        );
        metadata.add_translation(
            Some("Another Localized Product".to_owned()),
            Some("Localized description".to_owned()),
        );

        assert_eq!(
            detect_from_metadata("app.exe", &metadata),
            Some(KnownLauncher::HoYoPlay)
        );
        assert_eq!(
            detect_from_metadata(
                "app.exe",
                &VersionMetadata {
                    product_names: vec![
                        "Unrelated Product".to_owned(),
                        "Localized Product".to_owned(),
                        "Netmarble Game Launcher".to_owned(),
                    ],
                    file_descriptions: vec![
                        "A game executable".to_owned(),
                        "Localized description".to_owned(),
                    ],
                }
            ),
            Some(KnownLauncher::Netmarble)
        );
    }

    #[test]
    fn detection_is_case_insensitive() {
        assert_eq!(
            detect_from_metadata("hOyOpLaYlAuNcHeR.EXE", &VersionMetadata::default()),
            Some(KnownLauncher::HoYoPlay)
        );
        assert_eq!(
            detect_from_metadata("APP.EXE", &metadata(&["NETMARBLE LAUNCHER"], &[])),
            Some(KnownLauncher::Netmarble)
        );
    }

    #[test]
    fn does_not_flag_ordinary_games_or_generic_launcher_names() {
        assert_eq!(
            detect_from_metadata("GenshinImpact.exe", &metadata(&["Genshin Impact"], &[])),
            None
        );
        assert_eq!(
            detect_from_metadata("launcher.exe", &VersionMetadata::default()),
            None
        );
        assert_eq!(
            detect_from_metadata("Launcher.exe", &metadata(&["Unrelated Game"], &[])),
            None
        );
    }
}
