//! Mounted volumes and the hardware behind them. All queries are read-only.
use std::io;
use std::ptr::{null, null_mut};

use windows_sys::Win32::Foundation::{CloseHandle, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_SHARE_READ, FILE_SHARE_WRITE, GetDiskFreeSpaceExW, GetLogicalDrives,
    GetVolumeInformationW, OPEN_EXISTING,
};
use windows_sys::Win32::System::Diagnostics::Debug::{SEM_FAILCRITICALERRORS, SetErrorMode};
use windows_sys::Win32::System::IO::DeviceIoControl;
use windows_sys::Win32::System::Ioctl::{
    IOCTL_STORAGE_QUERY_PROPERTY, PropertyStandardQuery, STORAGE_DEVICE_DESCRIPTOR,
    STORAGE_PROPERTY_QUERY, StorageDeviceProperty,
};

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Volume {
    /// "H"
    pub letter: String,
    /// "H:\\"
    pub root: String,
    pub label: String,
    pub fs: String,
    pub serial: String,
    pub disk_model: String,
    /// Empty when the hardware does not report a usable serial number.
    pub disk_serial: String,
    pub total: i64,
    pub free: i64,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

fn from_wide(b: &[u16]) -> String {
    let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
    String::from_utf16_lossy(&b[..n])
}

/// Bit 0 = A:, bit 1 = B:, ... Cheap; does not touch the disks.
pub fn drive_mask() -> u32 {
    unsafe { GetLogicalDrives() }
}

/// Keeps Windows from showing "insert a disk" boxes for empty card readers.
pub fn quiet_errors() {
    unsafe { SetErrorMode(SEM_FAILCRITICALERRORS) };
}

pub fn parse_letter(s: &str) -> Option<char> {
    let t = s.trim().trim_end_matches(['\\', '/']).trim_end_matches(':');
    let mut it = t.chars();
    match (it.next(), it.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase()),
        _ => None,
    }
}

pub fn query(letter: char) -> io::Result<Volume> {
    let root = format!("{letter}:\\");
    let w = wide(&root);
    let (mut label, mut fs) = ([0u16; 261], [0u16; 261]);
    let mut serial = 0u32;
    let (mut total, mut free) = (0u64, 0u64);
    // SAFETY: every pointer refers to a live local buffer of the stated size.
    unsafe {
        if GetVolumeInformationW(
            w.as_ptr(),
            label.as_mut_ptr(),
            261,
            &mut serial,
            null_mut(),
            null_mut(),
            fs.as_mut_ptr(),
            261,
        ) == 0
            || GetDiskFreeSpaceExW(w.as_ptr(), null_mut(), &mut total, &mut free) == 0
        {
            return Err(io::Error::last_os_error());
        }
    }
    let (disk_model, disk_serial) = disk_info(letter).unwrap_or_default();
    Ok(Volume {
        letter: letter.to_string(),
        root,
        label: from_wide(&label),
        fs: from_wide(&fs),
        serial: format!("{serial:08X}"),
        disk_model,
        disk_serial,
        total: total as i64,
        free: free as i64,
    })
}

/// Every volume that can be read right now.
pub fn all() -> Vec<Volume> {
    let mask = drive_mask();
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter_map(|i| query((b'A' + i) as char).ok())
        .collect()
}

/// Model and serial number of the disk (needs no administrator rights).
fn disk_info(letter: char) -> Option<(String, String)> {
    let path = wide(&format!("\\\\.\\{letter}:"));
    // u64 elements keep the buffer aligned for the descriptor.
    let mut buf = [0u64; 512];
    let size = std::mem::size_of_val(&buf);
    let mut got = 0u32;
    let q = STORAGE_PROPERTY_QUERY {
        PropertyId: StorageDeviceProperty,
        QueryType: PropertyStandardQuery,
        AdditionalParameters: [0],
    };
    // SAFETY: access 0 only queries metadata; buffers are live and sized as stated.
    let ok = unsafe {
        let h = CreateFileW(
            path.as_ptr(),
            0,
            FILE_SHARE_READ | FILE_SHARE_WRITE,
            null(),
            OPEN_EXISTING,
            0,
            null_mut(),
        );
        if h == INVALID_HANDLE_VALUE {
            return None;
        }
        let ok = DeviceIoControl(
            h,
            IOCTL_STORAGE_QUERY_PROPERTY,
            (&raw const q).cast(),
            size_of::<STORAGE_PROPERTY_QUERY>() as u32,
            buf.as_mut_ptr().cast(),
            size as u32,
            &mut got,
            null_mut(),
        );
        CloseHandle(h);
        ok
    };
    if ok == 0 || (got as usize) < size_of::<STORAGE_DEVICE_DESCRIPTOR>() {
        return None;
    }
    // SAFETY: the driver filled at least one descriptor; the u8 view stays inside buf.
    let (d, bytes) = unsafe {
        (
            &*buf.as_ptr().cast::<STORAGE_DEVICE_DESCRIPTOR>(),
            std::slice::from_raw_parts(buf.as_ptr().cast::<u8>(), (got as usize).min(size)),
        )
    };
    let text = |off: u32| -> String {
        if off == 0 || off as usize >= bytes.len() {
            return String::new();
        }
        let b = &bytes[off as usize..];
        let n = b.iter().position(|&c| c == 0).unwrap_or(b.len());
        String::from_utf8_lossy(&b[..n]).trim().to_string()
    };
    let model = format!("{} {}", text(d.VendorIdOffset), text(d.ProductIdOffset));
    Some((
        model.trim().to_string(),
        usable_serial(text(d.SerialNumberOffset)),
    ))
}

/// USB docks often report an all-zero placeholder instead of the disk's serial number.
fn usable_serial(s: String) -> String {
    if s.trim_matches('0').is_empty() {
        String::new()
    } else {
        s
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn letters() {
        assert_eq!(parse_letter("h:"), Some('H'));
        assert_eq!(parse_letter("H:\\"), Some('H'));
        assert_eq!(parse_letter("h"), Some('H'));
        assert_eq!(parse_letter("H:\\tmp"), None);
        assert_eq!(parse_letter(""), None);
    }

    #[test]
    fn placeholder_serials() {
        assert_eq!(usable_serial("00000000".into()), "");
        assert_eq!(usable_serial("WD-0100".into()), "WD-0100");
    }

    #[test]
    fn system_drive() {
        let v = query('C').unwrap();
        assert_eq!(v.serial.len(), 8);
        assert!(v.total > v.free && v.free > 0);
    }
}
