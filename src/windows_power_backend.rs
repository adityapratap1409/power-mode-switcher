use std::io;
use std::mem::size_of;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{ERROR_NO_MORE_ITEMS, GetLastError, LocalFree};
use windows_sys::Win32::System::Power::{
    ACCESS_SCHEME, PowerEnumerate, PowerGetActiveScheme, PowerSetActiveScheme,
};
use windows_sys::core::GUID;

use crate::power_application::PowerSettingsBackend;
use crate::power_management::{
    get_ac_configured_power_mode, get_dc_configured_power_mode, guids_equal,
    set_ac_configured_power_mode_guid, set_dc_configured_power_mode_guid,
};

#[derive(Default)]
pub(crate) struct WindowsPowerSettingsBackend;

impl PowerSettingsBackend for WindowsPowerSettingsBackend {
    fn read_active_power_plan(&mut self) -> io::Result<GUID> {
        let mut active_scheme = null_mut();
        let error_code = unsafe { PowerGetActiveScheme(null_mut(), &mut active_scheme) };
        let scheme = if error_code == 0 && !active_scheme.is_null() {
            Some(unsafe { *active_scheme })
        } else {
            None
        };
        let free_error = free_allocated_guid(active_scheme);

        if error_code != 0 {
            let error = win32_error("PowerGetActiveScheme", error_code);
            return Err(with_cleanup_error(error, free_error));
        }
        if let Some(error) = free_error {
            return Err(error);
        }

        scheme.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "PowerGetActiveScheme succeeded with a null scheme pointer",
            )
        })
    }

    fn read_ac_power_mode(&mut self) -> io::Result<GUID> {
        get_ac_configured_power_mode()
    }

    fn read_dc_power_mode(&mut self) -> io::Result<GUID> {
        get_dc_configured_power_mode()
    }

    fn set_active_power_plan(&mut self, value: &GUID) -> io::Result<()> {
        if !is_power_scheme_available(value)? {
            return Err(io::Error::new(
                io::ErrorKind::NotFound,
                "Requested power plan is not available on this system",
            ));
        }

        let error_code = unsafe { PowerSetActiveScheme(null_mut(), value) };
        if error_code != 0 {
            return Err(win32_error("PowerSetActiveScheme", error_code));
        }

        Ok(())
    }

    fn set_ac_power_mode(&mut self, value: &GUID) -> io::Result<()> {
        set_ac_configured_power_mode_guid(value)
    }

    fn set_dc_power_mode(&mut self, value: &GUID) -> io::Result<()> {
        set_dc_configured_power_mode_guid(value)
    }
}

fn is_power_scheme_available(scheme: &GUID) -> io::Result<bool> {
    let mut index = 0;
    loop {
        let mut candidate = GUID::default();
        let mut buffer_size = size_of::<GUID>() as u32;
        let error_code = unsafe {
            PowerEnumerate(
                null_mut(),
                null(),
                null(),
                ACCESS_SCHEME,
                index,
                (&mut candidate as *mut GUID).cast(),
                &mut buffer_size,
            )
        };

        if error_code == ERROR_NO_MORE_ITEMS {
            return Ok(false);
        }
        if error_code != 0 {
            return Err(win32_error("PowerEnumerate", error_code));
        }
        if buffer_size < size_of::<GUID>() as u32 {
            return Err(io::Error::new(
                io::ErrorKind::InvalidData,
                format!("PowerEnumerate returned an undersized GUID at index {index}"),
            ));
        }
        if guids_equal(&candidate, scheme) {
            return Ok(true);
        }

        index = index.checked_add(1).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidData,
                "PowerEnumerate exhausted the power scheme index range",
            )
        })?;
    }
}

fn free_allocated_guid(guid: *mut GUID) -> Option<io::Error> {
    if guid.is_null() || unsafe { LocalFree(guid.cast()).is_null() } {
        return None;
    }

    let error_code = unsafe { GetLastError() };
    let error = if error_code == 0 {
        io::Error::other("LocalFree failed without setting a Win32 error")
    } else {
        io::Error::from_raw_os_error(error_code as i32)
    };
    Some(io::Error::new(
        error.kind(),
        format!("LocalFree failed with Win32 error {error_code}: {error}"),
    ))
}

fn win32_error(api: &str, error_code: u32) -> io::Error {
    let error = io::Error::from_raw_os_error(error_code as i32);
    io::Error::new(
        error.kind(),
        format!("{api} failed with Win32 error {error_code}: {error}"),
    )
}

fn with_cleanup_error(primary: io::Error, cleanup: Option<io::Error>) -> io::Error {
    match cleanup {
        Some(cleanup) => io::Error::new(
            primary.kind(),
            format!("{primary}; additionally, cleanup failed: {cleanup}"),
        ),
        None => primary,
    }
}
