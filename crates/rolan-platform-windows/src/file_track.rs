//! 文件追踪（PRD §5.2.5，替代 macOS 的 security-scoped bookmark）。
//!
//! 方案按优先级：
//! 1. 存 **卷 GUID + 文件 ID**（`GetFileInformationByHandleEx(FileIdInfo)`），
//!    解析时用卷根目录句柄 + `OpenFileById` 追踪同卷内移动/改名；
//! 2. 失败则回退路径存在性检查；
//! 3. 仍失败标记断链。
//!
//! **已知限制并接受**：跨卷移动、非 NTFS 卷（FAT32/exFAT U 盘）、
//! 网络路径不支持自动追踪，直接走断链流程。

use std::path::{Path, PathBuf};

use rolan_core::model::FileTrack;
use windows::Win32::Foundation::{CloseHandle, HANDLE, MAX_PATH};
use windows::Win32::Storage::FileSystem::{
    CreateFileW, FILE_ATTRIBUTE_NORMAL, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_READ,
    FILE_ID_DESCRIPTOR, FILE_ID_INFO, FILE_ID_TYPE, FILE_SHARE_DELETE, FILE_SHARE_READ,
    FILE_SHARE_WRITE, FileIdInfo, GetFileInformationByHandleEx, GetFinalPathNameByHandleW,
    GetVolumePathNameW, GetVolumeNameForVolumeMountPointW, OPEN_EXISTING, OpenFileById,
};

use crate::util::{WideString, wide_to_string};

/// 打开一个路径的句柄（目录也能打开，靠 `FILE_FLAG_BACKUP_SEMANTICS`）。
fn open_for_query(path: &Path) -> Option<HANDLE> {
    let wide = WideString::new(path);
    // SAFETY: wide 合法；共享模式最宽松，避免锁住用户文件
    let handle = unsafe {
        CreateFileW(
            wide.as_pcwstr(),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_ATTRIBUTE_NORMAL | FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    (!handle.is_invalid()).then_some(handle)
}

fn close(handle: HANDLE) {
    if !handle.is_invalid() {
        // SAFETY: handle 由 CreateFileW / OpenFileById 创建，仅关闭一次
        unsafe {
            let _ = CloseHandle(handle);
        }
    }
}

/// 该路径所在卷的挂载点（如 `C:\`）。
pub fn volume_mount_point(path: &Path) -> Option<PathBuf> {
    let wide = WideString::new(path);
    let mut buffer = [0u16; MAX_PATH as usize];
    // SAFETY: buffer 长度由数组类型保证
    unsafe { GetVolumePathNameW(wide.as_pcwstr(), &mut buffer) }.ok()?;
    let text = wide_to_string(&buffer);
    (!text.is_empty()).then(|| PathBuf::from(text))
}

/// 卷 GUID 路径（`\\?\Volume{...}\`），跨盘符改名后仍稳定。
pub fn volume_guid(path: &Path) -> Option<String> {
    let mount = volume_mount_point(path)?;
    let wide = WideString::new(&mount);
    let mut buffer = [0u16; 64];
    // SAFETY: buffer 长度足够容纳卷 GUID 路径
    unsafe { GetVolumeNameForVolumeMountPointW(wide.as_pcwstr(), &mut buffer) }.ok()?;
    let text = wide_to_string(&buffer);
    (!text.is_empty()).then_some(text)
}

/// 采集一个路径的追踪信息。非 NTFS / 网络路径会返回 None（按 PRD 接受该限制）。
pub fn capture(path: &Path) -> Option<FileTrack> {
    let handle = open_for_query(path)?;
    let mut info = FILE_ID_INFO::default();
    // SAFETY: handle 有效；缓冲类型与 FileIdInfo 约定一致
    let ok = unsafe {
        GetFileInformationByHandleEx(
            handle,
            FileIdInfo,
            std::ptr::from_mut(&mut info).cast(),
            std::mem::size_of::<FILE_ID_INFO>() as u32,
        )
    };
    close(handle);
    ok.ok()?;

    let guid = volume_guid(path)?;
    Some(FileTrack {
        volume_guid: guid,
        file_id: hex_of(&info.FileId.Identifier),
    })
}

/// 用追踪信息把文件找回来（同卷内移动 / 改名后依然有效）。
pub fn resolve(track: &FileTrack) -> Option<PathBuf> {
    let identifier = bytes_of(&track.file_id)?;
    // 卷根目录句柄：OpenFileById 需要一个同卷内的句柄作为锚点
    let volume = WideString::new(&track.volume_guid);
    // SAFETY: volume 是合法的卷 GUID 路径；以目录语义打开
    let volume_handle = unsafe {
        CreateFileW(
            volume.as_pcwstr(),
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            None,
        )
    }
    .ok()?;
    if volume_handle.is_invalid() {
        return None;
    }

    let mut descriptor = FILE_ID_DESCRIPTOR {
        dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32,
        Type: FILE_ID_TYPE(2), // ExtendedFileIdType
        ..Default::default()
    };
    descriptor.Anonymous.ExtendedFileId.Identifier = identifier;

    // SAFETY: volume_handle 与 descriptor 均有效
    let file = unsafe {
        OpenFileById(
            volume_handle,
            &descriptor,
            FILE_GENERIC_READ.0,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            None,
            FILE_FLAG_BACKUP_SEMANTICS,
        )
    };
    close(volume_handle);
    let file = file.ok()?;
    if file.is_invalid() {
        return None;
    }

    let mut buffer = [0u16; 1024];
    // SAFETY: file 有效；buffer 长度由数组类型保证
    let len = unsafe { GetFinalPathNameByHandleW(file, &mut buffer, Default::default()) };
    close(file);
    if len == 0 {
        return None;
    }
    let text = wide_to_string(&buffer);
    // 去掉 `\\?\` 前缀，回到用户可读路径
    let cleaned = text.strip_prefix(r"\\?\").unwrap_or(&text).to_string();
    (!cleaned.is_empty()).then(|| PathBuf::from(cleaned))
}

/// 完整的“定位”流程：文件 ID → 路径存在性 → 断链。
///
/// 返回 `Some(实际路径)` 表示仍然可用（可能与旧路径不同，调用方应回写）。
pub fn locate(track: Option<&FileTrack>, fallback_path: &str) -> Option<PathBuf> {
    if let Some(track) = track {
        if let Some(path) = resolve(track) {
            return Some(path);
        }
    }
    let path = PathBuf::from(fallback_path);
    path.exists().then_some(path)
}

fn hex_of(bytes: &[u8; 16]) -> String {
    let mut s = String::with_capacity(32);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

fn bytes_of(hex: &str) -> Option<[u8; 16]> {
    if hex.len() != 32 {
        return None;
    }
    let mut out = [0u8; 16];
    for (i, chunk) in hex.as_bytes().chunks_exact(2).enumerate() {
        let s = std::str::from_utf8(chunk).ok()?;
        out[i] = u8::from_str_radix(s, 16).ok()?;
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hex_round_trip() {
        let bytes: [u8; 16] = [
            0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0xf8, 0xf9, 0xfa, 0xfb, 0xfc, 0xfd,
            0xfe, 0xff,
        ];
        let hex = hex_of(&bytes);
        assert_eq!(hex.len(), 32);
        assert_eq!(hex, "000102030405060700000000000000ff".replace(
            "00000000000000ff",
            "f8f9fafbfcfdfeff"
        ));
        assert_eq!(bytes_of(&hex), Some(bytes));
        assert_eq!(bytes_of("short"), None);
        assert_eq!(bytes_of(&"z".repeat(32)), None);
    }

    #[test]
    fn volume_paths_are_resolvable_for_windows_dir() {
        let dir = Path::new(r"C:\Windows");
        let mount = volume_mount_point(dir);
        assert_eq!(mount.as_deref(), Some(Path::new(r"C:\")));
        let guid = volume_guid(dir);
        if let Some(g) = guid {
            assert!(g.starts_with(r"\\?\Volume{"), "{g}");
            assert!(g.ends_with('\\'), "{g}");
        }
    }

    #[test]
    fn capture_and_resolve_survive_a_rename() {
        // PRD §5.2.5 验收：把某个文件在同一磁盘内移动后仍能启动
        let dir = std::env::temp_dir().join("rolan-filetrack-test");
        std::fs::create_dir_all(&dir).unwrap();
        let original = dir.join("before.txt");
        std::fs::write(&original, b"hello").unwrap();

        let Some(track) = capture(&original) else {
            // 非 NTFS 的 TEMP（极少见）直接跳过
            let _ = std::fs::remove_dir_all(&dir);
            return;
        };
        assert_eq!(track.file_id.len(), 32);

        let renamed = dir.join("after.txt");
        std::fs::rename(&original, &renamed).unwrap();
        assert!(!original.exists());

        let found = resolve(&track).expect("同卷改名后应仍能用 FileId 找回");
        assert_eq!(
            found.file_name().and_then(|s| s.to_str()),
            Some("after.txt"),
            "{found:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn locate_falls_back_to_path_then_reports_broken() {
        // 有效路径、无追踪信息 → 走路径存在性
        assert!(locate(None, r"C:\Windows").is_some());
        // 无效路径、无追踪信息 → 断链
        assert!(locate(None, r"Z:\definitely\missing").is_none());
        // 无效追踪信息 + 有效路径 → 回退路径
        let bogus = FileTrack {
            volume_guid: r"\\?\Volume{00000000-0000-0000-0000-000000000000}\".into(),
            file_id: "0".repeat(32),
        };
        assert!(locate(Some(&bogus), r"C:\Windows").is_some());
    }
}
