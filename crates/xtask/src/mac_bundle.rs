//! The macOS app bundle (`docs/platforms.md`, "App bundle layout"): CEF on macOS runs only from
//! an `.app` with the framework and its helper apps inside. Same layout as cef-rs's
//! `bundle-cef-app` (`cef::build_util::mac`), written here without its dependencies:
//!
//! ```text
//! <target>/<profile>/meninx.app/Contents/
//!   Info.plist
//!   MacOS/meninx, MacOS/meninx-server, MacOS/remote/   (the app starts the server from its folder)
//!   Resources/
//!   Frameworks/Chromium Embedded Framework.framework
//!   Frameworks/meninx Helper.app, meninx Helper (GPU).app, (Renderer), (Plugin), (Alerts)
//!       each Contents/{Info.plist, MacOS/meninx Helper*} = a copy of `meninx-helper`
//! ```
//!
//! CEF finds the helpers by the main executable's name plus ` Helper`, ` Helper (GPU)`, ...
//! Never run on a Mac yet.

use std::path::{Path, PathBuf};
use std::process::Command;

const APP: &str = "meninx.app";
const NAME: &str = "meninx";
const IDENTIFIER: &str = "dev.meninx.meninx";
const FRAMEWORK: &str = "Chromium Embedded Framework.framework";
/// (name suffix, bundle id suffix) of CEF's helper apps.
const HELPERS: [(&str, &str); 5] = [
    ("", "helper"),
    (" (GPU)", "helper.gpu"),
    (" (Renderer)", "helper.renderer"),
    (" (Plugin)", "helper.plugin"),
    (" (Alerts)", "helper.alerts"),
];

/// Builds `<profile_dir>/meninx.app` from the binaries in `profile_dir` (`meninx`,
/// `meninx-server`, `meninx-helper`, optional `remote/`) and the CEF framework.
pub fn bundle(profile_dir: &Path) -> Result<PathBuf, String> {
    let framework = find_framework(profile_dir).ok_or(
        "Chromium Embedded Framework.framework not found (CEF_PATH, or cef-dll-sys's download in \
         <target>/<profile>/build/cef-dll-sys-*/out/cef_macos_<arch>)",
    )?;
    let app = profile_dir.join(APP);
    if app.exists() {
        std::fs::remove_dir_all(&app).map_err(|e| format!("removing {}: {e}", app.display()))?;
    }
    let contents = app.join("Contents");
    let macos = contents.join("MacOS");
    let frameworks = contents.join("Frameworks");
    for dir in [&macos, &frameworks, &contents.join("Resources")] {
        mkdir(dir)?;
    }
    write(&contents.join("Info.plist"), &info_plist(NAME, IDENTIFIER, false))?;
    copy(&profile_dir.join(NAME), &macos.join(NAME))?;
    copy(&profile_dir.join("meninx-server"), &macos.join("meninx-server"))?;
    let remote = profile_dir.join("remote");
    if remote.is_dir() {
        ditto(&remote, &macos.join("remote"))?;
    }
    ditto(&framework, &frameworks.join(FRAMEWORK))?;

    let helper_bin = profile_dir.join("meninx-helper");
    for (suffix, id) in HELPERS {
        let name = format!("{NAME} Helper{suffix}");
        let helper = frameworks.join(format!("{name}.app")).join("Contents");
        mkdir(&helper.join("MacOS"))?;
        write(&helper.join("Info.plist"), &info_plist(&name, &format!("{IDENTIFIER}.{id}"), true))?;
        copy(&helper_bin, &helper.join("MacOS").join(&name))?;
    }
    Ok(app)
}

/// `CEF_PATH` (itself or `<CEF_PATH>/<version>/cef_macos_<arch>`, as cef-dll-sys looks), else the
/// newest cef-dll-sys download in the build folder.
fn find_framework(profile_dir: &Path) -> Option<PathBuf> {
    let platform = format!("cef_macos_{}", std::env::consts::ARCH);
    let has = |dir: &Path| dir.join(FRAMEWORK).is_dir().then(|| dir.join(FRAMEWORK));
    if let Some(cef) = std::env::var_os("CEF_PATH").filter(|v| !v.is_empty()).map(PathBuf::from) {
        if let Some(f) = has(&cef) {
            return Some(f);
        }
        let versions = std::fs::read_dir(&cef).ok()?;
        return versions.flatten().find_map(|v| has(&v.path().join(&platform)));
    }
    let builds = std::fs::read_dir(profile_dir.join("build")).ok()?;
    builds
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("cef-dll-sys-"))
        .filter_map(|e| {
            let f = has(&e.path().join("out").join(&platform))?;
            let modified = std::fs::metadata(&f).and_then(|m| m.modified()).ok()?;
            Some((modified, f))
        })
        .max()
        .map(|(_, f)| f)
}

/// An `Info.plist` like cef-rs's `build_util::mac` writes (helpers: `LSUIElement`, no Dock icon).
fn info_plist(executable: &str, identifier: &str, helper: bool) -> String {
    let version = env!("CARGO_PKG_VERSION");
    let helper_keys = if helper { "\t<key>LSUIElement</key>\n\t<string>1</string>\n" } else { "" };
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDevelopmentRegion</key>
	<string>en</string>
	<key>CFBundleDisplayName</key>
	<string>{executable}</string>
	<key>CFBundleExecutable</key>
	<string>{executable}</string>
	<key>CFBundleIdentifier</key>
	<string>{identifier}</string>
	<key>CFBundleInfoDictionaryVersion</key>
	<string>6.0</string>
	<key>CFBundleName</key>
	<string>{executable}</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>{version}</string>
	<key>CFBundleSignature</key>
	<string>????</string>
	<key>CFBundleVersion</key>
	<string>{version}</string>
	<key>LSEnvironment</key>
	<dict>
		<key>MallocNanoZone</key>
		<string>0</string>
	</dict>
	<key>LSMinimumSystemVersion</key>
	<string>11.0</string>
{helper_keys}	<key>NSHighResolutionCapable</key>
	<true/>
	<key>NSSupportsAutomaticGraphicsSwitching</key>
	<true/>
</dict>
</plist>
"#
    )
}

fn mkdir(dir: &Path) -> Result<(), String> {
    std::fs::create_dir_all(dir).map_err(|e| format!("creating {}: {e}", dir.display()))
}

fn write(path: &Path, text: &str) -> Result<(), String> {
    std::fs::write(path, text).map_err(|e| format!("writing {}: {e}", path.display()))
}

/// Copies a binary (permissions included).
fn copy(from: &Path, to: &Path) -> Result<(), String> {
    std::fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copying {} to {}: {e}", from.display(), to.display()))
}

/// Copies a folder with `ditto`, which keeps a framework's symlinks and signatures.
fn ditto(from: &Path, to: &Path) -> Result<(), String> {
    let ok = Command::new("ditto").arg(from).arg(to).status().is_ok_and(|s| s.success());
    if ok { Ok(()) } else { Err(format!("ditto {} {} failed", from.display(), to.display())) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn helper_plist_hides_the_dock_icon() {
        let main = super::info_plist("meninx", "dev.meninx.meninx", false);
        let helper = super::info_plist("meninx Helper (GPU)", "dev.meninx.meninx.helper.gpu", true);
        assert!(!main.contains("LSUIElement"));
        assert!(helper.contains("<key>LSUIElement</key>"));
        assert!(helper.contains("<string>meninx Helper (GPU)</string>"));
    }
}
