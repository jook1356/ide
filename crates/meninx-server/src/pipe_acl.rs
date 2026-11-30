//! The daemon pipe's security descriptor (Windows).
//!
//! Without one, a named pipe takes the creating token's default DACL. A daemon that an SSH
//! relay starts runs with the SSH logon's token: for an administrator that is the full,
//! elevated token (High integrity), whose default DACL grants Administrators and SYSTEM only.
//! The same user's Meninx app on the desktop runs with the filtered token (Administrators
//! deny-only, Medium integrity) and got `ERROR_ACCESS_DENIED` (os error 5) for both connecting
//! and starting its own daemon (seen 2026-11-30). So the pipe names the user's SID (and
//! SYSTEM) itself, with a Medium label: any logon of the same user can connect, nobody else.

use std::io;

use tokio::net::windows::named_pipe::{NamedPipeServer, ServerOptions};
use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows_sys::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER,
    TokenUser,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

/// SDDL for the pipe: full access for SYSTEM and `user_sid`, protected (no inherited ACEs),
/// Medium mandatory label (no write-up), so a Medium-integrity client of an elevated
/// daemon is not refused by the integrity check either.
pub fn sddl(user_sid: &str) -> String {
    format!("D:P(A;;GA;;;SY)(A;;GA;;;{user_sid})S:(ML;;NW;;;ME)")
}

/// The current process user's SID as a string (`S-1-5-21-...`).
pub fn current_user_sid() -> io::Result<String> {
    // SAFETY: plain Win32 calls; the token handle is closed below, the buffer outlives every
    // use of the SID pointer inside it, and the string from `ConvertSidToStringSidW` is
    // NUL-terminated and freed with `LocalFree` after it is copied.
    unsafe {
        let mut token: HANDLE = std::ptr::null_mut();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token) == 0 {
            return Err(io::Error::last_os_error());
        }
        let result = (|| {
            let mut len = 0u32;
            GetTokenInformation(token, TokenUser, std::ptr::null_mut(), 0, &mut len);
            if len == 0 {
                return Err(io::Error::last_os_error());
            }
            // u64 words keep the buffer aligned for TOKEN_USER.
            let mut buf = vec![0u64; (len as usize).div_ceil(8)];
            if GetTokenInformation(token, TokenUser, buf.as_mut_ptr().cast(), len, &mut len) == 0 {
                return Err(io::Error::last_os_error());
            }
            let user = &*(buf.as_ptr() as *const TOKEN_USER);
            let mut wide: *mut u16 = std::ptr::null_mut();
            if ConvertSidToStringSidW(user.User.Sid, &mut wide) == 0 {
                return Err(io::Error::last_os_error());
            }
            let n = (0..).take_while(|&i| *wide.add(i) != 0).count();
            let sid = String::from_utf16_lossy(std::slice::from_raw_parts(wide, n));
            LocalFree(wide.cast());
            Ok(sid)
        })();
        CloseHandle(token);
        result
    }
}

/// Create one instance of the pipe `name` with the descriptor of [`sddl`] for the current
/// user. Falls back to the default descriptor (with a warning) when it cannot be built.
pub fn create(options: &ServerOptions, name: &str) -> io::Result<NamedPipeServer> {
    let sd = match current_user_sid().and_then(|sid| descriptor(&sddl(&sid))) {
        Ok(sd) => sd,
        Err(e) => {
            tracing::warn!("pipe security descriptor: {e}; using the default");
            return options.create(name);
        }
    };
    let mut attrs = SECURITY_ATTRIBUTES {
        nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: sd.0,
        bInheritHandle: 0,
    };
    // SAFETY: `attrs` is a valid SECURITY_ATTRIBUTES whose descriptor (`sd`) lives until the
    // call returns; the system copies it into the pipe object.
    unsafe { options.create_with_security_attributes_raw(name, (&raw mut attrs).cast()) }
}

/// A self-relative security descriptor from SDDL, freed on drop.
struct Descriptor(PSECURITY_DESCRIPTOR);

impl Drop for Descriptor {
    fn drop(&mut self) {
        // SAFETY: allocated by `ConvertStringSecurityDescriptorToSecurityDescriptorW`.
        unsafe { LocalFree(self.0) };
    }
}

fn descriptor(sddl: &str) -> io::Result<Descriptor> {
    let wide: Vec<u16> = sddl.encode_utf16().chain(Some(0)).collect();
    let mut sd: PSECURITY_DESCRIPTOR = std::ptr::null_mut();
    // SAFETY: `wide` is NUL-terminated; on success `sd` owns a LocalAlloc'd descriptor.
    let ok = unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            wide.as_ptr(),
            SDDL_REVISION_1,
            &mut sd,
            std::ptr::null_mut(),
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(Descriptor(sd))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn user_sid_and_descriptor() {
        let sid = current_user_sid().unwrap();
        assert!(sid.starts_with("S-1-"), "{sid}");
        let text = sddl(&sid);
        assert!(text.contains(&sid) && text.contains("(A;;GA;;;SY)"), "{text}");
        descriptor(&text).unwrap();
    }

    #[tokio::test]
    async fn pipe_with_descriptor_accepts_the_same_user() {
        let name = format!(r"\\.\pipe\meninx-test-acl-{}", std::process::id());
        let mut options = ServerOptions::new();
        options.first_pipe_instance(true).reject_remote_clients(true);
        let server = create(&options, &name).unwrap();
        let client = tokio::net::windows::named_pipe::ClientOptions::new().open(&name).unwrap();
        server.connect().await.unwrap();
        drop(client);
    }
}
