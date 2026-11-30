//! `scripts/package.sh` stages Wame.app and builds the installer package.
//!
//! Fixtures live in temp directories. The workspace version is read from the
//! root `Cargo.toml`, not from the script. Nothing here installs software or
//! reads a real home-folder path.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const UNINSTALL_BODY: &str = "#!/bin/sh\necho fixture-uninstall-marker\n";

const INFO_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
	<key>CFBundleDisplayName</key>
	<string>Wame</string>
	<key>CFBundleExecutable</key>
	<string>wame-tray</string>
	<key>CFBundleIdentifier</key>
	<string>dev.wame.tray</string>
	<key>CFBundleName</key>
	<string>Wame</string>
	<key>CFBundlePackageType</key>
	<string>APPL</string>
	<key>CFBundleShortVersionString</key>
	<string>@VERSION@</string>
	<key>CFBundleVersion</key>
	<string>@VERSION@</string>
	<key>LSMinimumSystemVersion</key>
	<string>13.0</string>
	<key>LSUIElement</key>
	<true/>
</dict>
</plist>
"#;

const COMPONENT_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<array>
	<dict>
		<key>BundleHasStrictIdentifier</key>
		<true/>
		<key>BundleIsRelocatable</key>
		<false/>
		<key>BundleIsVersionDowngrade</key>
		<false/>
		<key>BundleOverwriteAction</key>
		<string>upgrade</string>
		<key>RootRelativeBundlePath</key>
		<string>Applications/Wame.app</string>
	</dict>
</array>
</plist>
"#;

struct Fixture {
    home: tempfile::TempDir,
    packaging: PathBuf,
    dist: PathBuf,
    prebuilt: PathBuf,
    version: String,
}

#[test]
fn stage_only_builds_the_signed_bundle_and_stops() {
    let fixture = Fixture::create();
    let output = fixture.run(true);
    assert!(
        output.status.success(),
        "stage-only failed\n{}",
        output_text(&output)
    );

    let app = fixture.dist.join("stage/Applications/Wame.app");
    assert_bundle_layout(&app);
    assert_substituted_plist(
        &fixture.packaging.join("Info.plist.in"),
        &app,
        &fixture.version,
    );
    assert_uninstall_installed(&fixture, &app);
    assert_codesign(&app);
    assert!(
        !fixture.dist.join("Wame.pkg").exists(),
        "--stage-only must not write Wame.pkg"
    );
    assert!(
        !fixture
            .dist
            .join(format!("Wame-{}.pkg", fixture.version))
            .exists(),
        "--stage-only must not write the versioned package"
    );
    assert!(
        !fixture.dist.join("components").exists(),
        "--stage-only must not build a component package"
    );
}

#[test]
fn full_run_packages_only_the_app() {
    let fixture = Fixture::create();
    let output = fixture.run(false);
    assert!(
        output.status.success(),
        "package build failed\n{}",
        output_text(&output)
    );

    let versioned = fixture.dist.join(format!("Wame-{}.pkg", fixture.version));
    let latest = fixture.dist.join("Wame.pkg");
    assert!(versioned.is_file(), "missing {}", versioned.display());
    assert!(latest.is_file(), "missing {}", latest.display());
    assert_same_bytes(&versioned, &latest);
    assert_app_only_payload(&latest);
    assert_app_only_payload(&versioned);
    assert_component_package(&latest);
}

#[test]
fn distribution_naming_another_component_fails() {
    let fixture = Fixture::create();
    fs::write(
        fixture.packaging.join("distribution.xml"),
        distribution_xml_referencing(&fixture.version, "#Other.pkg"),
    )
    .expect("rewrite distribution");
    let output = fixture.run(false);
    assert!(
        !output.status.success(),
        "a distribution that references #Other.pkg must fail\n{}",
        output_text(&output)
    );
    let text = output_text(&output);
    assert!(
        text.contains("missing payload ./Applications/Wame.app/Contents/MacOS/wame")
            || text.contains("No package found"),
        "failure must name the missing payload or the distribution package\n{text}"
    );
}

impl Fixture {
    fn create() -> Self {
        let home = tempfile::tempdir().expect("temp home");
        let packaging = home.path().join("packaging");
        let dist = home.path().join("dist");
        let prebuilt = home.path().join("prebuilt");
        fs::create_dir_all(packaging.join("resources")).expect("resources");
        fs::create_dir_all(packaging.join("scripts")).expect("scripts");
        fs::create_dir_all(&prebuilt).expect("prebuilt");
        let version = workspace_version();
        fs::write(packaging.join("Info.plist.in"), INFO_PLIST).expect("Info.plist.in");
        fs::write(packaging.join("component.plist"), COMPONENT_PLIST).expect("component.plist");
        fs::write(
            packaging.join("distribution.xml"),
            distribution_xml(&version),
        )
        .expect("distribution.xml");
        fs::write(
            packaging.join("resources/welcome.html"),
            "<html><body>welcome</body></html>\n",
        )
        .expect("welcome");
        fs::write(
            packaging.join("resources/conclusion.html"),
            "<html><body>conclusion</body></html>\n",
        )
        .expect("conclusion");
        fs::write(packaging.join("scripts/preinstall"), "#!/bin/sh\nexit 0\n").expect("preinstall");
        fs::write(packaging.join("uninstall.sh"), UNINSTALL_BODY).expect("uninstall");
        set_mode(&packaging.join("uninstall.sh"), 0o644);
        let exe = PathBuf::from(env!("CARGO_BIN_EXE_wame"));
        fs::copy(&exe, prebuilt.join("wame")).expect("copy wame");
        fs::copy(&exe, prebuilt.join("wame-tray")).expect("copy wame-tray");
        Self {
            home,
            packaging,
            dist,
            prebuilt,
            version,
        }
    }

    fn run(&self, stage_only: bool) -> Output {
        let script = workspace_root().join("scripts/package.sh");
        let mut cmd = Command::new("/bin/sh");
        cmd.arg(&script);
        if stage_only {
            cmd.arg("--stage-only");
        }
        cmd.arg("--prebuilt").arg(&self.prebuilt);
        let cargo_dir = Path::new(env!("CARGO")).parent().expect("cargo directory");
        cmd.env(
            "PATH",
            format!("{}:/usr/bin:/bin:/usr/sbin:/sbin", cargo_dir.display()),
        );
        cmd.env("HOME", self.home.path());
        cmd.env("WAME_TEST", "1");
        cmd.env("SIGN_IDENTITY", "-");
        cmd.env("WAME_PACKAGING_DIR", &self.packaging);
        cmd.env("WAME_DIST_DIR", &self.dist);
        cmd.env("CARGO_TERM_COLOR", "never");
        cmd.env_remove("DEVELOPER_ID");
        cmd.env_remove("INSTALLER_IDENTITY");
        cmd.env_remove("NOTARY_PROFILE");
        if let Some(cargo_home) = std::env::var_os("CARGO_HOME") {
            cmd.env("CARGO_HOME", cargo_home);
        } else if let Some(home) = std::env::var_os("HOME") {
            cmd.env("CARGO_HOME", PathBuf::from(home).join(".cargo"));
        }
        cmd.current_dir(workspace_root());
        cmd.output().expect("spawn package.sh")
    }
}

fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .canonicalize()
        .expect("workspace root")
}

fn workspace_version() -> String {
    let manifest = include_str!("../../../Cargo.toml");
    let mut section = "";
    for line in manifest.lines() {
        let trimmed = line.trim();
        if let Some(name) = trimmed
            .strip_prefix('[')
            .and_then(|rest| rest.strip_suffix(']'))
        {
            section = name;
            continue;
        }
        if section == "workspace.package"
            && let Some(raw) = trimmed.strip_prefix("version")
        {
            let value = raw
                .trim()
                .trim_start_matches('=')
                .trim()
                .trim_matches('"')
                .to_string();
            assert!(
                value.bytes().all(|byte| byte.is_ascii_alphanumeric()
                    || matches!(byte, b'.' | b'-' | b'+' | b'_')),
                "workspace version {value:?} is not safe to embed"
            );
            return value;
        }
    }
    panic!("[workspace.package] version missing from Cargo.toml");
}

fn distribution_xml(version: &str) -> String {
    distribution_xml_referencing(version, "#WameComponent.pkg")
}

fn distribution_xml_referencing(version: &str, package_ref: &str) -> String {
    format!(
        r#"<?xml version="1.0" encoding="utf-8"?>
<installer-gui-script minSpecVersion="2">
    <title>Wame</title>
    <welcome file="welcome.html"/>
    <conclusion file="conclusion.html"/>
    <options customize="never" hostArchitectures="x86_64,arm64"/>
    <allowed-os-versions>
        <os-version min="13.0"/>
    </allowed-os-versions>
    <domains enable_localSystem="true"/>
    <choices-outline>
        <line choice="wame"/>
    </choices-outline>
    <choice id="wame" visible="false">
        <pkg-ref id="dev.wame.pkg"/>
    </choice>
    <pkg-ref id="dev.wame.pkg" version="{version}" auth="root">{package_ref}</pkg-ref>
</installer-gui-script>
"#
    )
}

fn assert_bundle_layout(app: &Path) {
    let contents = app.join("Contents");
    assert_names(
        &contents,
        &["Info.plist", "MacOS", "Resources", "_CodeSignature"],
    );
    assert_names(&contents.join("MacOS"), &["wame", "wame-tray"]);
    assert_names(&contents.join("Resources"), &["uninstall.sh"]);
    assert!(mach_o(&contents.join("MacOS/wame")), "wame is not Mach-O");
    assert!(
        mach_o(&contents.join("MacOS/wame-tray")),
        "wame-tray is not Mach-O"
    );
}

fn assert_substituted_plist(template_path: &Path, app: &Path, version: &str) {
    let template = fs::read_to_string(template_path).expect("read template");
    assert!(
        template.contains("@VERSION@"),
        "template must carry the @VERSION@ placeholder"
    );
    let expected = template.replace("@VERSION@", version);
    let actual = fs::read_to_string(app.join("Contents/Info.plist")).expect("read Info.plist");
    assert_eq!(actual, expected);
    assert!(!actual.contains("@VERSION@"));
    assert_eq!(
        plutil_raw(
            &app.join("Contents/Info.plist"),
            "CFBundleShortVersionString"
        ),
        version
    );
    assert_eq!(
        plutil_raw(&app.join("Contents/Info.plist"), "CFBundleVersion"),
        version
    );
}

fn assert_uninstall_installed(fixture: &Fixture, app: &Path) {
    let source = fixture.packaging.join("uninstall.sh");
    let staged = app.join("Contents/Resources/uninstall.sh");
    assert_eq!(
        mode_bits(&source),
        0o644,
        "fixture mode must not already be 0755"
    );
    assert_eq!(
        fs::read(&staged).expect("staged uninstall"),
        fs::read(&source).expect("fixture uninstall")
    );
    assert_eq!(mode_bits(&staged), 0o755);
    let text = fs::read_to_string(&staged).expect("uninstall text");
    assert!(text.contains("fixture-uninstall-marker"));
}

fn assert_codesign(app: &Path) {
    let verified = Command::new("/usr/bin/codesign")
        .args(["--verify", "--strict", "--verbose=2"])
        .arg(app)
        .output()
        .expect("codesign verify");
    assert!(
        verified.status.success(),
        "codesign --verify --strict failed\n{}",
        output_text(&verified)
    );
    let inner = codesign_display(&app.join("Contents/MacOS/wame"));
    assert!(
        inner.lines().any(|line| line == "Identifier=dev.wame.cli"),
        "inner identifier\n{inner}"
    );
    let bundle = codesign_display(app);
    assert!(
        bundle
            .lines()
            .any(|line| line == "Identifier=dev.wame.tray"),
        "app identifier\n{bundle}"
    );
}

fn assert_app_only_payload(pkg: &Path) {
    let output = Command::new("/usr/sbin/pkgutil")
        .arg("--payload-files")
        .arg(pkg)
        .output()
        .expect("pkgutil");
    assert!(
        output.status.success(),
        "pkgutil --payload-files failed\n{}",
        output_text(&output)
    );
    let mut lines: Vec<String> = String::from_utf8(output.stdout)
        .expect("payload utf-8")
        .lines()
        .map(str::to_string)
        .collect();
    lines.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    assert!(
        lines
            .iter()
            .any(|line| line == "./Applications/Wame.app/Contents/MacOS/wame"),
        "payload missing the wame binary: {lines:?}"
    );
    for line in &lines {
        let allowed = line == "."
            || line == "./Applications"
            || line == "./Applications/Wame.app"
            || line.starts_with("./Applications/Wame.app/");
        assert!(allowed, "payload path outside the app: {line}");
        let relative = line.strip_prefix("./").unwrap_or(line);
        assert!(
            relative != "Library" && !relative.starts_with("Library/"),
            "payload path under Library: {line}"
        );
        for component in relative.split('/') {
            assert!(
                !component.starts_with("._") && component != ".DS_Store",
                "payload contains AppleDouble or Finder junk: {line}"
            );
        }
    }
    assert!(
        lines
            .iter()
            .all(|line| !line.contains("/._") && !line.contains("/.__")),
        "payload-files lists an AppleDouble path: {lines:?}"
    );
}

fn assert_component_package(pkg: &Path) {
    let parent = tempfile::tempdir().expect("expand dir");
    let expanded = parent.path().join("product");
    let output = Command::new("/usr/sbin/pkgutil")
        .args(["--expand"])
        .arg(pkg)
        .arg(&expanded)
        .output()
        .expect("pkgutil --expand");
    assert!(
        output.status.success(),
        "pkgutil --expand failed\n{}",
        output_text(&output)
    );
    let component = expanded.join("WameComponent.pkg");
    let package_info = component.join("PackageInfo");
    assert!(
        package_info.is_file(),
        "component PackageInfo missing under {}; entries {:?}",
        expanded.display(),
        sorted_names(&expanded)
    );
    let info = fs::read_to_string(&package_info).expect("read PackageInfo");
    assert!(
        info.contains("relocatable=\"false\""),
        "PackageInfo must mark the bundle not relocatable:\n{info}"
    );
    // pkg-info relocatable="false" is always written for install-location /.
    // BundleIsRelocatable=false is the empty <relocate/> element; a child
    // bundle there means the component plist was not applied.
    assert!(
        info.contains("<relocate/>"),
        "component plist must keep the bundle from being relocated:\n{info}"
    );
    assert_bom_owners_are_root(&component.join("Bom"));
    assert_payload_owners_are_root_wheel(&component.join("Payload"));
}

fn assert_bom_owners_are_root(bom: &Path) {
    let output = Command::new("/usr/bin/lsbom")
        .arg(bom)
        .output()
        .expect("lsbom");
    assert!(
        output.status.success(),
        "lsbom failed\n{}",
        output_text(&output)
    );
    let text = String::from_utf8(output.stdout).expect("lsbom utf-8");
    let mut saw = false;
    for line in text.lines() {
        let fields: Vec<&str> = line.split('\t').collect();
        assert!(fields.len() >= 3, "lsbom line {line}");
        assert_eq!(fields[2], "0/0", "owner of {}", fields[0]);
        saw = true;
    }
    assert!(saw, "component bom is empty");
}

fn assert_payload_owners_are_root_wheel(payload: &Path) {
    let mut gzip = Command::new("/usr/bin/gzip")
        .arg("-dc")
        .arg(payload)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("gzip");
    let gzip_stdout = gzip.stdout.take().expect("gzip stdout");
    let cpio = Command::new("/usr/bin/cpio")
        .arg("-tv")
        .stdin(gzip_stdout)
        .output()
        .expect("cpio");
    let gzip_status = gzip.wait().expect("gzip wait");
    assert!(gzip_status.success(), "gzip -dc failed: {}", gzip_status);
    assert!(
        cpio.status.success(),
        "cpio -tv failed\n{}",
        output_text(&cpio)
    );
    let listing = String::from_utf8(cpio.stdout).expect("cpio utf-8");
    let mut saw = false;
    for line in listing.lines() {
        if line.is_empty() {
            continue;
        }
        let fields: Vec<&str> = line.split_whitespace().collect();
        if fields.len() >= 2 && fields[1] == "blocks" {
            continue;
        }
        assert!(
            fields.len() >= 4,
            "cpio listing line has no owner and group: {line}"
        );
        assert_eq!(fields[2], "root", "cpio owner\n{line}");
        assert_eq!(fields[3], "wheel", "cpio group\n{line}");
        saw = true;
    }
    assert!(saw, "cpio listing was empty\n{listing}");
}

fn codesign_display(path: &Path) -> String {
    let output = Command::new("/usr/bin/codesign")
        .args(["-dv"])
        .arg(path)
        .output()
        .expect("codesign -dv");
    assert!(
        output.status.success(),
        "codesign -dv failed\n{}",
        output_text(&output)
    );
    format!(
        "{}{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}

fn plutil_raw(path: &Path, key: &str) -> String {
    let output = Command::new("/usr/bin/plutil")
        .args(["-extract", key, "raw", "-o", "-"])
        .arg(path)
        .output()
        .expect("plutil");
    assert!(
        output.status.success(),
        "plutil -extract {key} failed\n{}",
        output_text(&output)
    );
    String::from_utf8(output.stdout)
        .expect("plutil utf-8")
        .trim()
        .to_string()
}

fn assert_same_bytes(left: &Path, right: &Path) {
    let left_bytes = fs::read(left).expect("read left pkg");
    let right_bytes = fs::read(right).expect("read right pkg");
    assert_eq!(
        left_bytes.len(),
        right_bytes.len(),
        "package sizes differ: {} vs {}",
        left.display(),
        right.display()
    );
    if let Some(index) = left_bytes
        .iter()
        .zip(right_bytes.iter())
        .position(|(left_byte, right_byte)| left_byte != right_byte)
    {
        panic!(
            "packages differ at byte {index}: {} vs {}",
            left.display(),
            right.display()
        );
    }
}

fn mach_o(path: &Path) -> bool {
    let bytes = fs::read(path).expect("read binary");
    let Some(magic) = bytes.first_chunk::<4>() else {
        return false;
    };
    matches!(
        magic,
        [0xfe, 0xed, 0xfa, 0xce]
            | [0xfe, 0xed, 0xfa, 0xcf]
            | [0xce, 0xfa, 0xed, 0xfe]
            | [0xcf, 0xfa, 0xed, 0xfe]
            | [0xca, 0xfe, 0xba, 0xbe]
            | [0xbe, 0xba, 0xfe, 0xca]
    )
}

fn assert_names(dir: &Path, expected: &[&str]) {
    let actual = sorted_names(dir);
    let expected: Vec<String> = expected.iter().map(|name| (*name).to_string()).collect();
    assert_eq!(actual, expected, "{}", dir.display());
}

fn sorted_names(dir: &Path) -> Vec<String> {
    let mut names = Vec::new();
    for entry in fs::read_dir(dir).expect("read dir") {
        let entry = entry.expect("dir entry");
        names.push(entry.file_name().to_string_lossy().into_owned());
    }
    names.sort_by(|left, right| left.as_bytes().cmp(right.as_bytes()));
    names
}

fn mode_bits(path: &Path) -> u32 {
    fs::metadata(path).expect("metadata").permissions().mode() & 0o777
}

fn set_mode(path: &Path, mode: u32) {
    let mut permissions = fs::metadata(path).expect("metadata").permissions();
    permissions.set_mode(mode);
    fs::set_permissions(path, permissions).expect("chmod");
}

fn output_text(output: &Output) -> String {
    format!(
        "status: {}\nstdout:\n{}\nstderr:\n{}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    )
}
