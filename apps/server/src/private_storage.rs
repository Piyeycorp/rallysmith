//! Local account-private storage. This does not isolate same-user processes.
use std::{io, path::Path};

#[cfg(windows)]
mod windows {
    use super::*;
    use std::{
        ffi::c_void,
        os::windows::{ffi::OsStrExt, fs::MetadataExt},
        ptr,
    };

    #[repr(C)]
    struct SecurityAttributes {
        length: u32,
        descriptor: *mut c_void,
        inherit: i32,
    }
    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn OpenProcessToken(process: *mut c_void, access: u32, token: *mut *mut c_void) -> i32;
        fn GetTokenInformation(
            token: *mut c_void,
            class: u32,
            data: *mut c_void,
            length: u32,
            needed: *mut u32,
        ) -> i32;
        fn ConvertSidToStringSidW(sid: *mut c_void, text: *mut *mut u16) -> i32;
        fn ConvertStringSidToSidW(text: *const u16, sid: *mut *mut c_void) -> i32;
        fn EqualSid(first: *const c_void, second: *const c_void) -> i32;
        fn ConvertStringSecurityDescriptorToSecurityDescriptorW(
            text: *const u16,
            revision: u32,
            descriptor: *mut *mut c_void,
            size: *mut u32,
        ) -> i32;
        fn ConvertSecurityDescriptorToStringSecurityDescriptorW(
            descriptor: *mut c_void,
            revision: u32,
            info: u32,
            text: *mut *mut u16,
            size: *mut u32,
        ) -> i32;
        fn GetNamedSecurityInfoW(
            path: *const u16,
            kind: u32,
            info: u32,
            owner: *mut *mut c_void,
            group: *mut *mut c_void,
            dacl: *mut *mut c_void,
            sacl: *mut *mut c_void,
            descriptor: *mut *mut c_void,
        ) -> u32;
    }
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentProcess() -> *mut c_void;
        fn CloseHandle(handle: *mut c_void) -> i32;
        fn LocalFree(memory: *mut c_void) -> *mut c_void;
        fn CreateDirectoryW(path: *const u16, attributes: *const SecurityAttributes) -> i32;
    }
    struct LocalMemory(*mut c_void);
    impl Drop for LocalMemory {
        fn drop(&mut self) {
            unsafe {
                LocalFree(self.0);
            }
        }
    }
    fn denied() -> io::Error {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "storage permissions are not account-private",
        )
    }
    fn wide(path: &Path) -> Vec<u16> {
        path.as_os_str().encode_wide().chain(Some(0)).collect()
    }
    unsafe fn text(pointer: *const u16) -> String {
        let mut length = 0;
        unsafe {
            while *pointer.add(length) != 0 {
                length += 1;
            }
            String::from_utf16_lossy(std::slice::from_raw_parts(pointer, length))
        }
    }
    fn user_sid() -> io::Result<String> {
        unsafe {
            let mut token = ptr::null_mut();
            if OpenProcessToken(GetCurrentProcess(), 8, &mut token) == 0 {
                return Err(io::Error::last_os_error());
            }
            let result = (|| {
                let mut needed = 0;
                GetTokenInformation(token, 1, ptr::null_mut(), 0, &mut needed);
                if needed < std::mem::size_of::<usize>() as u32 || needed > 1_048_576 {
                    return Err(denied());
                }
                // A usize buffer gives TOKEN_USER's SID pointer its required alignment.
                let mut data =
                    vec![0usize; (needed as usize).div_ceil(std::mem::size_of::<usize>())];
                if GetTokenInformation(token, 1, data.as_mut_ptr().cast(), needed, &mut needed) == 0
                {
                    return Err(io::Error::last_os_error());
                }
                let sid = *(data.as_ptr() as *const *mut c_void);
                let mut string = ptr::null_mut();
                if ConvertSidToStringSidW(sid, &mut string) == 0 {
                    return Err(io::Error::last_os_error());
                }
                let _allocation = LocalMemory(string.cast());
                Ok(text(string))
            })();
            CloseHandle(token);
            result
        }
    }
    fn same_sid(first: &str, second: &str) -> io::Result<bool> {
        // SDDL uses aliases such as LA, LG and SY for some numeric token SIDs.
        // Decode both spellings; an alias grants authority only for that exact SID.
        unsafe {
            let mut first_sid = ptr::null_mut();
            if ConvertStringSidToSidW(wide(Path::new(first)).as_ptr(), &mut first_sid) == 0 {
                return Err(denied());
            }
            let _first = LocalMemory(first_sid);
            let mut second_sid = ptr::null_mut();
            if ConvertStringSidToSidW(wide(Path::new(second)).as_ptr(), &mut second_sid) == 0 {
                return Err(denied());
            }
            let _second = LocalMemory(second_sid);
            Ok(EqualSid(first_sid, second_sid) != 0)
        }
    }
    pub fn check_parent(path: &Path) -> io::Result<()> {
        check_host_path(path, true)
    }
    pub fn check_host_file(path: &Path) -> io::Result<()> {
        check_host_path(path, false)
    }
    fn check_host_path(path: &Path, directory: bool) -> io::Result<()> {
        let metadata = std::fs::symlink_metadata(path)?;
        if (directory && !metadata.is_dir())
            || (!directory && !metadata.is_file())
            || metadata.file_attributes() & 0x400 != 0
        {
            return Err(denied());
        }
        let user = user_sid()?;
        unsafe {
            let mut descriptor = ptr::null_mut();
            let code = GetNamedSecurityInfoW(
                wide(path).as_ptr(),
                1,
                5,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            );
            if code != 0 {
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            let _descriptor = LocalMemory(descriptor);
            let mut string = ptr::null_mut();
            if ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                1,
                5,
                &mut string,
                ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let _string = LocalMemory(string.cast());
            validate_host_sddl(&text(string), &user, directory && path.parent().is_none())
        }
    }
    fn validate_host_sddl(sddl: &str, user: &str, root: bool) -> io::Result<()> {
        let Some((owner, dacl)) = sddl.split_once("D:") else {
            return Err(denied());
        };
        let trusted_installer_root =
            root && owner == "O:S-1-5-80-956008885-3418522649-1831038044-1853292631-2271478464";
        if !same_sid(owner.strip_prefix("O:").ok_or_else(denied)?, user)?
            && owner != "O:SY"
            && owner != "O:BA"
            && !trusted_installer_root
        {
            return Err(denied());
        }
        let Some(start) = dacl.find('(') else {
            return Err(denied());
        };
        let mut remaining = &dacl[start..];
        while let Some(ace) = remaining.strip_prefix('(') {
            let Some(end) = ace.find(')') else {
                return Err(denied());
            };
            let f: Vec<_> = ace[..end].split(';').collect();
            if f.len() != 6 || !f[3].is_empty() || !f[4].is_empty() {
                return Err(denied());
            }
            if f[0] == "A" && !same_sid(f[5], user)? && !["SY", "BA", "OW"].contains(&f[5]) {
                // Inherit-only ACEs do not grant access to this ancestor.
                if f[1].contains("IO") {
                    remaining = &ace[end + 1..];
                    continue;
                }
                // Other principals may traverse/read this existing parent, but not alter it.
                let rights = if let Some(hex) = f[2].strip_prefix("0x") {
                    u32::from_str_radix(hex, 16).map_err(|_| denied())?
                } else {
                    match f[2] {
                        "FR" => 0x120089,
                        "FX" => 0x1200a0,
                        "GR" => 0x80000000,
                        "GX" => 0x20000000,
                        "LC" if root => 0x4,
                        _ => return Err(denied()),
                    }
                };
                // Windows volume roots permit other users to create their own
                // children. That cannot replace an existing checked child;
                // delete-child/delete/ownership/DACL writes remain forbidden.
                let root_create = if root { 0x6 } else { 0 };
                if rights & !(0x1200a9 | 0x80000000 | 0x20000000 | root_create) != 0 {
                    return Err(denied());
                }
            } else if f[0] != "A" && f[0] != "D" {
                return Err(denied());
            }
            remaining = &ace[end + 1..];
        }
        if !remaining.is_empty() {
            return Err(denied());
        }
        Ok(())
    }
    pub fn check(path: &Path) -> io::Result<()> {
        let metadata = std::fs::symlink_metadata(path)?;
        if metadata.file_attributes() & 0x400 != 0 {
            return Err(denied());
        }
        let user = user_sid()?;
        unsafe {
            let mut descriptor = ptr::null_mut();
            let code = GetNamedSecurityInfoW(
                wide(path).as_ptr(),
                1,
                5,
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                ptr::null_mut(),
                &mut descriptor,
            );
            if code != 0 {
                return Err(io::Error::from_raw_os_error(code as i32));
            }
            let _descriptor = LocalMemory(descriptor);
            let mut string = ptr::null_mut();
            if ConvertSecurityDescriptorToStringSecurityDescriptorW(
                descriptor,
                1,
                5,
                &mut string,
                ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let _string = LocalMemory(string.cast());
            validate_private_sddl(&text(string), &user, metadata.is_dir())
        }
    }
    fn validate_private_sddl(sddl: &str, user: &str, directory: bool) -> io::Result<()> {
        let Some((owner, dacl)) = sddl.split_once("D:") else {
            return Err(denied());
        };
        if !same_sid(owner.strip_prefix("O:").ok_or_else(denied)?, user)? {
            return Err(denied());
        }
        let Some(start) = dacl.find('(') else {
            return Err(denied());
        };
        let flags = &dacl[..start];
        if flags.contains("NO_ACCESS_CONTROL") || (directory && !flags.contains('P')) {
            return Err(denied());
        }
        let mut remaining = &dacl[start..];
        let mut user_allow = false;
        while let Some(ace) = remaining.strip_prefix('(') {
            let Some(end) = ace.find(')') else {
                return Err(denied());
            };
            let fields: Vec<_> = ace[..end].split(';').collect();
            if fields.len() != 6
                || fields[0] != "A"
                || fields[2] != "FA"
                || !fields[3].is_empty()
                || !fields[4].is_empty()
            {
                return Err(denied());
            }
            let user_ace = same_sid(fields[5], user)?;
            if !user_ace && fields[5] != "SY" {
                return Err(denied());
            }
            // Only the inheritance flags emitted for our simple allow ACEs are accepted.
            let ace_flags = fields[1]
                .replace("OI", "")
                .replace("CI", "")
                .replace("ID", "");
            if !ace_flags.is_empty() {
                return Err(denied());
            }
            user_allow |= user_ace;
            remaining = &ace[end + 1..];
        }
        if !remaining.is_empty() || !user_allow {
            return Err(denied());
        }
        Ok(())
    }
    pub fn create(path: &Path) -> io::Result<()> {
        create_directory(path, true)
    }
    pub fn create_new(path: &Path) -> io::Result<()> {
        create_directory(path, false)
    }
    fn create_directory(path: &Path, allow_existing: bool) -> io::Result<()> {
        let user = user_sid()?;
        let sddl: Vec<u16> = format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)")
            .encode_utf16()
            .chain(Some(0))
            .collect();
        unsafe {
            let mut descriptor = ptr::null_mut();
            if ConvertStringSecurityDescriptorToSecurityDescriptorW(
                sddl.as_ptr(),
                1,
                &mut descriptor,
                ptr::null_mut(),
            ) == 0
            {
                return Err(io::Error::last_os_error());
            }
            let _descriptor = LocalMemory(descriptor);
            let attributes = SecurityAttributes {
                length: std::mem::size_of::<SecurityAttributes>() as u32,
                descriptor,
                inherit: 0,
            };
            if CreateDirectoryW(wide(path).as_ptr(), &attributes) == 0 {
                let err = io::Error::last_os_error();
                if !allow_existing || err.raw_os_error() != Some(183) {
                    return Err(err);
                }
            }
        }
        check(path)
    }

    #[cfg(test)]
    mod acl_tests {
        use super::*;

        fn numeric_sid(alias: &str) -> String {
            unsafe {
                let mut sid = ptr::null_mut();
                assert_ne!(
                    ConvertStringSidToSidW(wide(Path::new(alias)).as_ptr(), &mut sid),
                    0
                );
                let _sid = LocalMemory(sid);
                let mut string = ptr::null_mut();
                assert_ne!(ConvertSidToStringSidW(sid, &mut string), 0);
                let _string = LocalMemory(string.cast());
                text(string)
            }
        }

        fn roundtrip_sddl(sddl: &str) -> String {
            unsafe {
                let mut descriptor = ptr::null_mut();
                assert_ne!(
                    ConvertStringSecurityDescriptorToSecurityDescriptorW(
                        wide(Path::new(sddl)).as_ptr(),
                        1,
                        &mut descriptor,
                        ptr::null_mut()
                    ),
                    0
                );
                let _descriptor = LocalMemory(descriptor);
                let mut string = ptr::null_mut();
                assert_ne!(
                    ConvertSecurityDescriptorToStringSecurityDescriptorW(
                        descriptor,
                        1,
                        5,
                        &mut string,
                        ptr::null_mut()
                    ),
                    0
                );
                let _string = LocalMemory(string.cast());
                text(string)
            }
        }

        #[test]
        fn private_acl_accepts_native_aliases_only_as_the_same_user() {
            for alias in ["SY", "LA", "LG"] {
                let user = numeric_sid(alias);
                let sddl =
                    roundtrip_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)"));
                assert!(sddl.starts_with(&format!("O:{alias}D:")), "{sddl}");
                assert!(
                    validate_private_sddl(&sddl, &user, true).is_ok(),
                    "{alias}: {sddl}"
                );
            }
        }

        #[test]
        fn host_acl_accepts_native_user_aliases_for_owner_and_write_grants() {
            for alias in ["LA", "LG"] {
                let user = numeric_sid(alias);
                let sddl = roundtrip_sddl(&format!("O:{user}D:P(A;OICI;FA;;;{user})"));
                assert!(
                    validate_host_sddl(&sddl, &user, false).is_ok(),
                    "{alias}: {sddl}"
                );
                // Keep the owner numeric to exercise trustee matching independently.
                assert!(
                    validate_host_sddl(&format!("O:{user}D:P(A;;FA;;;{alias})"), &user, false)
                        .is_ok()
                );
            }
        }

        #[test]
        fn private_acl_rejects_other_owners_principals_masks_and_unprotected_directories() {
            let user = "S-1-5-21-1-2-3-1000";
            let good = format!("O:{user}D:P(A;OICI;FA;;;{user})(A;OICI;FA;;;SY)");
            assert!(validate_private_sddl(&good, user, true).is_ok());
            for sddl in [
                good.replacen(&format!("O:{user}"), "O:SY", 1),
                good.replacen(&format!("O:{user}"), "O:LA", 1),
                good.replacen(&format!("O:{user}"), "O:LG", 1),
                good.replace("D:P", "D:"),
                good.replacen(";FA;", ";FR;", 1),
                good.replacen("(A;", "(D;", 1),
                good.replacen(";OICI;", ";OICIIO;", 1),
                format!("{good}(A;;FA;;;WD)"),
                format!("{good}(A;;FA;;;LA)"),
                format!("{good}(A;;FA;;;LG)"),
                format!("O:{user}D:P(A;;FA;;;SY)"),
            ] {
                assert_eq!(
                    validate_private_sddl(&sddl, user, true).unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied,
                    "{sddl}"
                );
            }
        }

        #[test]
        fn host_acl_preserves_owner_and_other_principal_write_boundaries() {
            let user = "S-1-5-21-1-2-3-1000";
            let good = format!("O:{user}D:P(A;;FA;;;{user})(A;;FA;;;BA)(A;;FA;;;SY)");
            assert!(validate_host_sddl(&good, user, false).is_ok());
            assert!(validate_host_sddl(&format!("{good}(A;;FR;;;WD)"), user, false).is_ok());
            for sddl in [
                good.replacen(&format!("O:{user}"), "O:LA", 1),
                good.replacen(&format!("O:{user}"), "O:LG", 1),
                format!("{good}(A;;FA;;;LA)"),
                format!("{good}(A;;FA;;;LG)"),
                format!("{good}(A;;FA;;;WD)"),
                format!("{good}(A;;0x10000;;;WD)"),
            ] {
                assert_eq!(
                    validate_host_sddl(&sddl, user, false).unwrap_err().kind(),
                    io::ErrorKind::PermissionDenied,
                    "{sddl}"
                );
            }
        }
    }
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::{
        fs::{self, DirBuilder},
        os::unix::fs::{DirBuilderExt, MetadataExt},
    };

    unsafe extern "C" {
        fn geteuid() -> u32;
    }

    fn current_uid() -> u32 {
        // uid_t is an unsigned 32-bit integer on the supported Linux/macOS hosts.
        unsafe { geteuid() }
    }

    fn denied() -> io::Error {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "storage permissions are not account-private",
        )
    }

    pub fn check(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.uid() != current_uid() {
            return Err(denied());
        }
        let mode = metadata.mode() & 0o7777;
        if metadata.is_dir() {
            // Owner-only, readable/searchable. An existing read-only directory
            // is safe; writes still fail naturally if its owner cannot write.
            if mode & !0o700 != 0 || mode & 0o500 != 0o500 {
                return Err(denied());
            }
        } else if metadata.is_file() {
            // Credentials and database files must not be executable, shared,
            // unreadable, or aliased through another hard link.
            if mode & !0o600 != 0 || mode & 0o400 == 0 || metadata.nlink() != 1 {
                return Err(denied());
            }
        } else {
            // Includes symbolic links, sockets, devices and named pipes.
            return Err(denied());
        }
        check_acl(path, &metadata)
    }

    pub fn check_parent(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_dir() || (metadata.uid() != current_uid() && metadata.uid() != 0) {
            return Err(denied());
        }
        let mode = metadata.mode() & 0o7777;
        // Root-owned sticky temporary directories protect each user's existing
        // children from other users. Do not extend this exception to directories
        // owned by another untrusted account, even when they have the sticky bit.
        let trusted_sticky = metadata.uid() == 0 && mode & 0o1000 != 0;
        if mode & 0o6000 != 0 || (mode & 0o022 != 0 && !trusted_sticky) {
            return Err(denied());
        }
        check_acl(path, &metadata)
    }

    pub fn check_host_file(path: &Path) -> io::Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if !metadata.is_file()
            || metadata.uid() != current_uid()
            || metadata.mode() & 0o022 != 0
            || metadata.nlink() != 1
        {
            return Err(denied());
        }
        check_acl(path, &metadata)
    }

    pub fn create(path: &Path) -> io::Result<()> {
        create_directory(path, true)
    }

    pub fn create_new(path: &Path) -> io::Result<()> {
        create_directory(path, false)
    }

    fn create_directory(path: &Path, allow_existing: bool) -> io::Result<()> {
        let parent = path
            .parent()
            .filter(|parent| !parent.as_os_str().is_empty())
            .unwrap_or_else(|| Path::new("."));
        check_parent(parent)?;
        // mkdir applies this mode atomically, subject only to a more restrictive
        // umask. Never expose a default-permission directory and chmod it later.
        match DirBuilder::new().mode(0o700).create(path) {
            Ok(()) => {}
            Err(error) if allow_existing && error.kind() == io::ErrorKind::AlreadyExists => {}
            Err(error) => return Err(error),
        }
        if !fs::symlink_metadata(path)?.is_dir() {
            return Err(denied());
        }
        check(path)
    }

    #[cfg(not(target_os = "macos"))]
    fn check_acl(_: &Path, _: &fs::Metadata) -> io::Result<()> {
        // Linux POSIX access ACL grants are bounded by the group mode mask,
        // which check() requires to be empty for private entries.
        Ok(())
    }

    #[cfg(target_os = "macos")]
    fn check_acl(path: &Path, expected: &fs::Metadata) -> io::Result<()> {
        use std::{
            ffi::{c_int, c_void},
            os::{fd::AsRawFd, unix::fs::OpenOptionsExt},
            ptr,
        };

        // Darwin's extended ACLs can grant access beyond POSIX mode bits. Reject
        // every allow entry, including inherited grants and grants to the owner.
        // Deny-only ACLs (such as a home directory's deny-delete entry) are safe.
        // API definitions: Apple's Libc include/sys/acl.h and acl_get_entry(3).
        const ACL_TYPE_EXTENDED: c_int = 0x100;
        const ACL_FIRST_ENTRY: c_int = 0;
        const ACL_NEXT_ENTRY: c_int = -1;
        const ACL_EXTENDED_DENY: c_int = 2;
        const EINVAL: i32 = 22;
        const ENOENT: i32 = 2;
        const O_NOFOLLOW: i32 = 0x100;
        const O_EVTONLY: i32 = 0x8000;
        unsafe extern "C" {
            fn acl_get_fd_np(fd: c_int, kind: c_int) -> *mut c_void;
            fn acl_valid(acl: *mut c_void) -> c_int;
            fn acl_get_entry(acl: *mut c_void, id: c_int, entry: *mut *mut c_void) -> c_int;
            fn acl_get_tag_type(entry: *mut c_void, tag: *mut c_int) -> c_int;
            fn acl_free(acl: *mut c_void) -> c_int;
        }
        struct Acl(*mut c_void);
        impl Drop for Acl {
            fn drop(&mut self) {
                unsafe { acl_free(self.0) };
            }
        }

        // Inspect the same inode, without following a final symlink or requiring
        // read access to a search-only parent directory. O_EVTONLY descriptors
        // support metadata queries without opening the object for data I/O.
        let file = fs::OpenOptions::new()
            .read(true)
            .custom_flags(O_NOFOLLOW | O_EVTONLY)
            .open(path)?;
        let actual = file.metadata()?;
        if actual.dev() != expected.dev()
            || actual.ino() != expected.ino()
            || actual.uid() != expected.uid()
            || actual.mode() != expected.mode()
            // A directory gains links when other callers create subdirectories.
            // File aliases remain forbidden; directory link-count drift does not
            // change the pinned inode, ownership, mode or extended ACL policy.
            || (expected.is_file() && actual.nlink() != expected.nlink())
        {
            return Err(denied());
        }
        let raw_acl = unsafe { acl_get_fd_np(file.as_raw_fd(), ACL_TYPE_EXTENDED) };
        if raw_acl.is_null() {
            let error = io::Error::last_os_error();
            // Apple's acl_get_fd_np uses filesec_get_property(FILESEC_ACL),
            // which reports ENOENT for an absent ACL. The descriptor pins an
            // existing inode, ruling out a missing pathname as that cause.
            return if error.raw_os_error() == Some(ENOENT) {
                Ok(())
            } else {
                Err(error)
            };
        }
        let acl = Acl(raw_acl);
        if unsafe { acl_valid(acl.0) } != 0 {
            return Err(io::Error::last_os_error());
        }
        let mut id = ACL_FIRST_ENTRY;
        loop {
            let mut entry = ptr::null_mut();
            if unsafe { acl_get_entry(acl.0, id, &mut entry) } != 0 {
                let error = io::Error::last_os_error();
                // Darwin returns -1/EINVAL at the end, including an empty ACL.
                // acl_valid above excludes an invalid ACL; ids are known constants.
                return if error.raw_os_error() == Some(EINVAL) {
                    Ok(())
                } else {
                    Err(error)
                };
            }
            let mut tag = 0;
            if unsafe { acl_get_tag_type(entry, &mut tag) } != 0 {
                return Err(io::Error::last_os_error());
            }
            if tag != ACL_EXTENDED_DENY {
                return Err(denied());
            }
            id = ACL_NEXT_ENTRY;
        }
    }

    #[cfg(all(test, target_os = "macos"))]
    mod acl_metadata_tests {
        use super::*;
        use std::os::unix::fs::OpenOptionsExt;

        struct Fixture(std::path::PathBuf);
        impl Fixture {
            fn new() -> Self {
                let mut nonce = [0; 16];
                getrandom::fill(&mut nonce).unwrap();
                let path = std::env::temp_dir()
                    .canonicalize()
                    .unwrap()
                    .join(format!("rs-acl-{}", hex::encode(nonce)));
                DirBuilder::new().mode(0o700).create(&path).unwrap();
                Self(path)
            }
        }
        impl Drop for Fixture {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }

        #[test]
        fn directory_child_creation_does_not_invalidate_acl_inspection() {
            let fixture = Fixture::new();
            let before = fs::symlink_metadata(&fixture.0).unwrap();
            DirBuilder::new()
                .mode(0o700)
                .create(fixture.0.join("child"))
                .unwrap();
            let after = fs::symlink_metadata(&fixture.0).unwrap();
            let result = check_acl(&fixture.0, &before);
            assert!(
                result.is_ok(),
                "child creation changed directory links {} -> {}: {result:?}",
                before.nlink(),
                after.nlink()
            );
        }

        #[test]
        fn file_link_creation_still_invalidates_acl_inspection() {
            let fixture = Fixture::new();
            let path = fixture.0.join("private");
            fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(0o600)
                .open(&path)
                .unwrap();
            let before = fs::symlink_metadata(&path).unwrap();
            fs::hard_link(&path, fixture.0.join("alias")).unwrap();
            assert_eq!(
                check_acl(&path, &before).unwrap_err().kind(),
                io::ErrorKind::PermissionDenied
            );
        }
    }
}

#[cfg(unix)]
pub use unix::{check, check_host_file, check_parent, create, create_new};
#[cfg(windows)]
pub use windows::{check, check_host_file, check_parent, create, create_new};

/// Every existing ancestor must retain trusted ownership and write integrity.
pub fn check_host_parents(path: &Path) -> io::Result<()> {
    for ancestor in path.ancestors() {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => check_parent(ancestor)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => continue,
            Err(error) => return Err(error),
        }
    }
    Ok(())
}
#[cfg(not(any(windows, unix)))]
pub fn check(_: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::Unsupported,
        "local account storage is unavailable on this platform",
    ))
}
#[cfg(not(any(windows, unix)))]
pub fn create(path: &Path) -> io::Result<()> {
    check(path)
}
#[cfg(not(any(windows, unix)))]
pub fn create_new(path: &Path) -> io::Result<()> {
    check(path)
}
#[cfg(not(any(windows, unix)))]
pub fn check_parent(path: &Path) -> io::Result<()> {
    check(path)
}

#[cfg(all(test, windows))]
mod tests {
    #[test]
    fn fresh_directory_claim_has_exactly_one_concurrent_winner() {
        use std::sync::{Arc, Barrier};
        let mut nonce = [0; 16];
        getrandom::fill(&mut nonce).unwrap();
        let parent = std::env::temp_dir().join(format!("rallysmith-claim-{}", hex::encode(nonce)));
        super::create_new(&parent).unwrap();
        let target = parent.join("project");
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = target.clone();
                let start = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    start.wait();
                    super::create_new(&path)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|e| e.kind() == std::io::ErrorKind::AlreadyExists)
        );
        super::check(&target).unwrap();
        std::fs::remove_dir(target).unwrap();
        std::fs::remove_dir(parent).unwrap();
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::*;
    use std::{
        fs::{self, DirBuilder, OpenOptions, Permissions},
        os::unix::{
            fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink},
            net::UnixListener,
        },
        path::PathBuf,
        sync::{Arc, Barrier},
    };

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let mut nonce = [0; 16];
            getrandom::fill(&mut nonce).unwrap();
            let path = std::env::temp_dir()
                .canonicalize()
                .unwrap()
                // Keep this short enough for macOS Unix-domain socket paths.
                .join(format!("rs-{}", hex::encode(nonce)));
            DirBuilder::new().mode(0o700).create(&path).unwrap();
            Self(path)
        }

        fn file(&self, name: &str, mode: u32) -> PathBuf {
            let path = self.0.join(name);
            OpenOptions::new()
                .write(true)
                .create_new(true)
                .mode(mode)
                .open(&path)
                .unwrap();
            fs::set_permissions(&path, Permissions::from_mode(mode)).unwrap();
            path
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            // Tests may deliberately make the fixture parent unwriteable.
            let _ = fs::set_permissions(&self.0, Permissions::from_mode(0o700));
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn denied(result: io::Result<()>) {
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::PermissionDenied);
    }

    #[test]
    fn creates_private_directory_and_preserves_exclusive_claim() {
        let fixture = Fixture::new();
        let path = fixture.0.join("storage");
        create_new(&path).unwrap();
        let metadata = fs::symlink_metadata(&path).unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o700);
        assert_eq!(metadata.uid(), fs::metadata(&fixture.0).unwrap().uid());
        check(&path).unwrap();
        create(&path).unwrap();
        assert_eq!(
            create_new(&path).unwrap_err().kind(),
            io::ErrorKind::AlreadyExists
        );
    }

    #[test]
    fn rejects_existing_shared_directory_without_repairing_or_removing_data() {
        let fixture = Fixture::new();
        let path = fixture.0.join("storage");
        DirBuilder::new().mode(0o700).create(&path).unwrap();
        fs::write(path.join("existing"), b"preserve me").unwrap();
        fs::set_permissions(&path, Permissions::from_mode(0o750)).unwrap();
        denied(create(&path));
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o7777, 0o750);
        assert_eq!(fs::read(path.join("existing")).unwrap(), b"preserve me");
    }

    #[test]
    fn accepts_private_files_and_read_only_owner_permissions() {
        let fixture = Fixture::new();
        check(&fixture.file("private", 0o600)).unwrap();
        check(&fixture.file("read-only", 0o400)).unwrap();
        fs::set_permissions(&fixture.0, Permissions::from_mode(0o500)).unwrap();
        check(&fixture.0).unwrap();
    }

    #[test]
    fn rejects_shared_executable_special_or_unreadable_file_permissions() {
        let fixture = Fixture::new();
        for mode in [0o640, 0o604, 0o660, 0o700, 0o4600, 0o200] {
            let path = fixture.file(&format!("mode-{mode:o}"), mode);
            denied(check(&path));
            assert_eq!(fs::metadata(path).unwrap().mode() & 0o7777, mode);
        }
    }

    #[test]
    fn rejects_symbolic_links_and_nonregular_files() {
        let fixture = Fixture::new();
        let file = fixture.file("private", 0o600);
        for (name, target) in [
            ("file-link", file),
            ("dir-link", fixture.0.clone()),
            ("missing-link", fixture.0.join("absent")),
        ] {
            let link = fixture.0.join(name);
            symlink(target, &link).unwrap();
            denied(check(&link));
            denied(check_parent(&link));
            denied(create(&link));
        }
        let socket = fixture.0.join("socket");
        let _listener = UnixListener::bind(&socket).unwrap();
        denied(check(&socket));
        denied(check_parent(&socket));
    }

    #[test]
    fn rejects_multiple_links_to_private_file() {
        let fixture = Fixture::new();
        let file = fixture.file("private", 0o600);
        let alias = fixture.0.join("alias");
        fs::hard_link(&file, &alias).unwrap();
        denied(check(&file));
        denied(check(&alias));
    }

    #[test]
    fn refuses_creation_below_shared_or_symlink_parent() {
        let fixture = Fixture::new();
        let shared = fixture.0.join("shared");
        DirBuilder::new().mode(0o700).create(&shared).unwrap();
        fs::set_permissions(&shared, Permissions::from_mode(0o777)).unwrap();
        let target = shared.join("storage");
        denied(create_new(&target));
        assert!(!target.exists());
        let link = fixture.0.join("linked-parent");
        symlink(&shared, &link).unwrap();
        denied(create_new(&link.join("storage")));
        assert!(!target.exists());
    }

    #[test]
    fn existing_private_file_cannot_be_adopted_as_directory() {
        let fixture = Fixture::new();
        let file = fixture.file("private", 0o600);
        denied(create(&file));
        assert!(file.is_file());
    }

    #[cfg(target_os = "macos")]
    fn chmod_acl(path: &Path, arguments: &[&str]) {
        let output = std::process::Command::new("/bin/chmod")
            .args(arguments)
            .arg(path)
            .output()
            .unwrap();
        assert!(output.status.success(), "chmod ACL: {:?}", output.stderr);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn rejects_extended_allow_acl_even_when_posix_modes_are_private() {
        let fixture = Fixture::new();
        let file = fixture.file("private", 0o600);
        chmod_acl(&file, &["+a", "everyone allow read"]);
        assert_eq!(fs::metadata(&file).unwrap().mode() & 0o7777, 0o600);
        denied(check(&file));
        chmod_acl(&file, &["-N"]);
        check(&file).unwrap();
        chmod_acl(&fixture.0, &["+a", "everyone allow list"]);
        denied(check(&fixture.0));
        denied(check_parent(&fixture.0));
        let target = fixture.0.join("storage");
        denied(create_new(&target));
        assert!(!target.exists());
        chmod_acl(&fixture.0, &["-N"]);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn accepts_deny_only_acl_on_private_entries_and_parents() {
        let fixture = Fixture::new();
        let file = fixture.file("private", 0o600);
        chmod_acl(&file, &["+a", "everyone deny delete"]);
        check(&file).unwrap();
        chmod_acl(&file, &["-N"]);
        chmod_acl(&fixture.0, &["+a", "everyone deny delete"]);
        check(&fixture.0).unwrap();
        check_parent(&fixture.0).unwrap();
        create_new(&fixture.0.join("storage")).unwrap();
        chmod_acl(&fixture.0, &["-N"]);
    }

    #[test]
    fn parents_may_be_readable_but_must_not_be_writable_by_other_users() {
        let fixture = Fixture::new();
        for mode in [0o700, 0o755, 0o711] {
            fs::set_permissions(&fixture.0, Permissions::from_mode(mode)).unwrap();
            check_parent(&fixture.0).unwrap();
        }
        for mode in [0o770, 0o777, 0o775] {
            fs::set_permissions(&fixture.0, Permissions::from_mode(mode)).unwrap();
            denied(check_parent(&fixture.0));
        }
        fs::set_permissions(&fixture.0, Permissions::from_mode(0o700)).unwrap();
        denied(check_parent(&fixture.file("file", 0o600)));
    }

    #[test]
    fn sticky_shared_parent_requires_root_ownership() {
        let fixture = Fixture::new();
        fs::set_permissions(&fixture.0, Permissions::from_mode(0o1777)).unwrap();
        if fs::metadata(&fixture.0).unwrap().uid() == 0 {
            check_parent(&fixture.0).unwrap();
        } else {
            denied(check_parent(&fixture.0));
        }
        let temp = std::env::temp_dir().canonicalize().unwrap();
        let metadata = fs::metadata(&temp).unwrap();
        if metadata.uid() == 0 && metadata.mode() & 0o1000 != 0 {
            check_parent(&temp).unwrap();
        }
    }

    #[test]
    fn rejects_foreign_owner_when_running_as_root() {
        let fixture = Fixture::new();
        if fs::metadata(&fixture.0).unwrap().uid() != 0 {
            // Changing an inode's owner requires privileges; unprivileged runs
            // still cover the normal current-owner success cases above.
            return;
        }
        let path = fixture.file("foreign", 0o600);
        std::os::unix::fs::chown(&path, Some(1), None).unwrap();
        denied(check(&path));
        fs::remove_file(&path).unwrap();
        let directory = fixture.0.join("foreign-dir");
        DirBuilder::new().mode(0o700).create(&directory).unwrap();
        std::os::unix::fs::chown(&directory, Some(1), None).unwrap();
        denied(check(&directory));
        denied(check_parent(&directory));
    }

    #[test]
    fn fresh_directory_claim_has_exactly_one_concurrent_winner() {
        let fixture = Fixture::new();
        let target = fixture.0.join("storage");
        let barrier = Arc::new(Barrier::new(8));
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let path = target.clone();
                let start = Arc::clone(&barrier);
                std::thread::spawn(move || {
                    start.wait();
                    create_new(&path)
                })
            })
            .collect();
        let results: Vec<_> = handles.into_iter().map(|t| t.join().unwrap()).collect();
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        assert!(
            results
                .iter()
                .filter_map(|r| r.as_ref().err())
                .all(|error| { error.kind() == io::ErrorKind::AlreadyExists })
        );
        check(&target).unwrap();
    }
}
