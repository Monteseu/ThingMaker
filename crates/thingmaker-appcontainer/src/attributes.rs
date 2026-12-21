//! OpenCode on Windows walks every path component with lstat. Allow the
//! AppContainer to read the attributes of ancestor directories only.
use super::imp::{container_sid, wide};
use std::{
    collections::BTreeSet,
    ffi::c_void,
    fs::OpenOptions,
    io,
    os::windows::{fs::OpenOptionsExt, io::AsRawHandle},
    path::Path,
    ptr::{null, null_mut},
};
use windows_sys::Win32::{
    Foundation::{CloseHandle, LocalFree},
    Security::{
        ACCESS_ALLOWED_ACE, ACL,
        Authorization::{
            EXPLICIT_ACCESS_W, GRANT_ACCESS, GetSecurityInfo, SE_FILE_OBJECT, SetEntriesInAclW,
            TRUSTEE_IS_SID, TRUSTEE_W,
        },
        DACL_SECURITY_INFORMATION, EqualSid, GetAce, INHERIT_ONLY_ACE,
        InitializeSecurityDescriptor, PSID, SECURITY_DESCRIPTOR, SetKernelObjectSecurity,
        SetSecurityDescriptorDacl,
    },
    Storage::FileSystem::{
        FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT, FILE_READ_ATTRIBUTES,
        READ_CONTROL, WRITE_DAC,
    },
    System::Threading::{GetExitCodeProcess, INFINITE, WaitForSingleObject},
    UI::{
        Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW},
        WindowsAndMessaging::SW_HIDE,
    },
};

pub const ATTRIBUTES_ARG: &str = "--thingmaker-opencode-attributes";

struct Allocation(*mut c_void);
impl Drop for Allocation {
    fn drop(&mut self) {
        unsafe {
            LocalFree(self.0);
        }
    }
}

fn attributes(path: &Path, sid: PSID, writable: bool) -> io::Result<()> {
    let file = OpenOptions::new()
        .access_mode(if writable {
            READ_CONTROL | WRITE_DAC
        } else {
            READ_CONTROL
        })
        .custom_flags(FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let handle = file.as_raw_handle();
    let mut acl: *mut ACL = null_mut();
    let mut sd = null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut acl,
            null_mut(),
            &mut sd,
        )
    };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _original = Allocation(sd);
    if acl.is_null() {
        return Ok(());
    }
    for index in 0..unsafe { (*acl).AceCount } {
        let mut ace = null_mut();
        if unsafe { GetAce(acl, index.into(), &mut ace) } == 0 {
            return Err(io::Error::last_os_error());
        }
        let allow = ace.cast::<ACCESS_ALLOWED_ACE>();
        // ACCESS_ALLOWED_ACE_TYPE is zero. Read the SID only for this layout.
        if unsafe {
            (*allow).Header.AceType == 0
                && u32::from((*allow).Header.AceFlags) & INHERIT_ONLY_ACE == 0
                && (*allow).Mask & FILE_READ_ATTRIBUTES != 0
                && EqualSid((&raw mut (*allow).SidStart).cast(), sid) != 0
        } {
            return Ok(());
        }
    }
    if !writable {
        return attributes(path, sid, true);
    }
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: FILE_READ_ATTRIBUTES,
        grfAccessMode: GRANT_ACCESS,
        grfInheritance: 0,
        Trustee: TRUSTEE_W {
            TrusteeForm: TRUSTEE_IS_SID,
            ptstrName: sid.cast(),
            ..Default::default()
        },
    };
    let mut merged = null_mut();
    let status = unsafe { SetEntriesInAclW(1, &entry, acl, &mut merged) };
    if status != 0 {
        return Err(io::Error::from_raw_os_error(status as i32));
    }
    let _merged = Allocation(merged.cast());
    let mut descriptor = SECURITY_DESCRIPTOR::default();
    let ptr = (&raw mut descriptor).cast();
    // SetKernelObjectSecurity applies only to this open directory handle.
    // SetNamedSecurityInfo would recursively propagate DACLs to children.
    if unsafe {
        InitializeSecurityDescriptor(ptr, 1) == 0
            || SetSecurityDescriptorDacl(ptr, 1, merged, 0) == 0
            || SetKernelObjectSecurity(handle, DACL_SECURITY_INFORMATION, ptr) == 0
    } {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub fn grant_opencode_paths(workspace: &Path, home: &Path) -> io::Result<()> {
    let sid = container_sid().map_err(io::Error::other)?;
    let mut seen = BTreeSet::new();
    for root in [workspace, home] {
        let root = root.canonicalize()?;
        if !root.is_dir() {
            return Err(io::Error::other("Expected a directory"));
        }
        for path in root.ancestors().skip(1) {
            if seen.insert(path.to_owned()) {
                attributes(path, sid.0, false)?;
            }
        }
    }
    Ok(())
}

pub fn prepare_opencode_paths(workspace: &Path, home: &Path) -> Result<(), String> {
    match grant_opencode_paths(workspace, home) {
        Ok(()) => return Ok(()),
        Err(error) if error.kind() != io::ErrorKind::PermissionDenied => {
            return Err(error.to_string());
        }
        Err(_) => {}
    }
    let verb = wide("runas");
    let exe = wide(
        &std::env::current_exe()
            .map_err(|e| e.to_string())?
            .to_string_lossy(),
    );
    let parameters = wide(&format!(
        "{} {} {}",
        ATTRIBUTES_ARG,
        super::quote(&workspace.to_string_lossy()),
        super::quote(&home.to_string_lossy())
    ));
    let mut info = SHELLEXECUTEINFOW::default();
    info.cbSize = std::mem::size_of_val(&info) as u32;
    info.fMask = SEE_MASK_NOCLOSEPROCESS;
    info.lpVerb = verb.as_ptr();
    info.lpFile = exe.as_ptr();
    info.lpParameters = parameters.as_ptr();
    info.lpDirectory = null();
    info.nShow = SW_HIDE;
    if unsafe { ShellExecuteExW(&mut info) } == 0 || info.hProcess.is_null() {
        return Err(
            "Windows did not authorize reading parent-folder attributes for OpenCode.".into(),
        );
    }
    let mut code = 1;
    unsafe {
        WaitForSingleObject(info.hProcess, INFINITE);
        GetExitCodeProcess(info.hProcess, &mut code);
        CloseHandle(info.hProcess);
    }
    if code != 0 {
        return Err("Windows could not prepare directory attributes for OpenCode.".into());
    }
    Ok(())
}
