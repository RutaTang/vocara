//! The installer's decisions, on every platform: the identity it pins and
//! the requirement it builds, the notarization policy, what it reads out of
//! `hdiutil`'s property lists (hostile volume names included), why a copy
//! cannot replace itself, and the swap helper — its text, and the script
//! itself run against dummy bundles with a recording opener (with `ditto`
//! on a Mac; elsewhere a `cp -R` stands in for it).

use std::ffi::OsString;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};
use std::process::Command;

use super::*;
use crate::self_update::{ensure_upgrade, files::clear_finished_swaps};

fn identity(identifier: &str, team: &str) -> SigningIdentity {
    SigningIdentity {
        identifier: identifier.into(),
        team: team.into(),
    }
}

/// Whether this process may write where it has no permission (root): the
/// checks that rest on permissions say nothing then.
pub(crate) fn root() -> bool {
    // SAFETY: `geteuid` has no preconditions and cannot fail.
    unsafe { libc::geteuid() == 0 }
}

/// The requirement names an Apple anchor, the Developer ID intermediate and
/// leaf OIDs, the running app's own identifier, and the team from the leaf
/// certificate — and it carries the leading `=`, since codesign reads a
/// `-R` argument without it as a path to a compiled requirement. (On a Mac,
/// `macos::tests` has `csreq` compile it.)
#[test]
fn the_requirement_pins_developer_id_the_identifier_and_the_team() {
    let arg = requirement_arg(&identity("com.rutatang.vocara", "TP7LCYW3NY")).unwrap();
    assert!(arg.starts_with("=anchor apple generic and "), "{arg}");
    for clause in [
        "identifier \"com.rutatang.vocara\"",
        "certificate 1[field.1.2.840.113635.100.6.2.6] exists",
        "certificate leaf[field.1.2.840.113635.100.6.1.13] exists",
        "certificate leaf[subject.OU] = \"TP7LCYW3NY\"",
    ] {
        assert!(arg.contains(clause), "missing {clause:?} in {arg}");
    }
    assert_eq!(arg.matches(" and ").count(), 4, "{arg}");
}

/// Both values are interpolated into a requirement expression, so anything
/// that could close a quote and bolt on another clause is refused outright.
#[test]
fn the_requirement_refuses_values_that_could_reshape_it() {
    for bad in [
        "",
        "AB\" or anchor apple generic and \"",
        "AB CDE",
        "AB-CD",
        "TP7LCYW3NY\n",
        "ÄBC",
    ] {
        assert!(
            requirement_arg(&identity("com.rutatang.vocara", bad)).is_err(),
            "team {bad:?}"
        );
    }
    for bad in [
        "",
        "com.x\" or anchor apple",
        "com x",
        "com/x",
        "com.x)",
        "com.x\nand",
    ] {
        assert!(
            requirement_arg(&identity(bad, "TP7LCYW3NY")).is_err(),
            "identifier {bad:?}"
        );
    }
}

#[test]
fn the_signing_identity_is_read_from_codesigns_output() {
    let text = "Executable=/Applications/vocara.app/Contents/MacOS/vocara\n\
                Identifier=com.rutatang.vocara\n\
                Format=app bundle with Mach-O universal (x86_64 arm64)\n\
                CodeDirectory v=20500 size=1234 flags=0x10000(runtime) hashes=30+7 location=embedded\n\
                Authority=Developer ID Application: Weizhi Tang (TP7LCYW3NY)\n\
                Authority=Developer ID Certification Authority\n\
                Authority=Apple Root CA\n\
                TeamIdentifier=TP7LCYW3NY\n";
    assert_eq!(
        parse_signing_identity(text).unwrap(),
        identity("com.rutatang.vocara", "TP7LCYW3NY")
    );
    // Ad hoc (bundle.sh's local builds): no team, nothing to anchor to.
    let err = parse_signing_identity(
        "Identifier=com.rutatang.vocara\nSignature=adhoc\nTeamIdentifier=not set\n",
    )
    .unwrap_err();
    assert!(err.contains("no Team Identifier"), "{err}");
    // Unsigned: codesign prints neither.
    assert!(parse_signing_identity("code object is not signed at all\n").is_err());
    // A value outside the plain character set is refused, not escaped.
    assert!(parse_signing_identity("Identifier=a\"b\nTeamIdentifier=ABC\n").is_err());
    assert!(parse_signing_identity("Identifier=a\nTeamIdentifier=A\"B\n").is_err());
}

/// The shipped stance, pinned: an un-notarized image is refused in-app.
///
/// This pins the Rust half alone: nothing in `cargo test` reads a workflow.
/// The drift that hurts is the other one — a release.yml edit that lets a
/// signed DMG ship without a ticket while this still demands one — and that
/// is caught in the workflow, by release.yml's "A signed DMG is a notarized
/// DMG" step, its own step so that narrowing the notarizing step cannot
/// carry the assertion away with it.
#[test]
fn the_shipped_policy_demands_a_notarization_ticket() {
    let err = notarization_gate(Err("rejected".into()), REQUIRE_NOTARIZATION)
        .expect_err("an un-notarized image must not be installed in-app");
    assert!(err.contains("not notarized"), "{err}");
    assert_eq!(notarization_gate(Ok(()), REQUIRE_NOTARIZATION), Ok(None));
}

/// The admitting branch is still reachable and still not silent, so a
/// future rollback to `false` cannot make an un-notarized install quiet.
#[test]
fn admitting_an_unnotarized_image_still_says_why() {
    let admitted = notarization_gate(Err("rejected".into()), false).unwrap();
    assert!(
        admitted
            .as_deref()
            .is_some_and(|r| r.contains("not notarized")),
        "{admitted:?}"
    );
    assert_eq!(notarization_gate(Ok(()), false), Ok(None));
}

#[test]
fn the_bundle_is_found_from_the_executable() {
    assert_eq!(
        installed_bundle_of(Path::new("/Applications/vocara.app/Contents/MacOS/vocara")),
        Some(PathBuf::from("/Applications/vocara.app"))
    );
    assert_eq!(
        installed_bundle_of(Path::new("/Applications/Vocara.APP/Contents/MacOS/vocara")),
        Some(PathBuf::from("/Applications/Vocara.APP"))
    );
    // A `cargo run` build, and the tests: no bundle, nothing to swap.
    assert_eq!(
        installed_bundle_of(Path::new("/src/rust/target/debug/vocara")),
        None
    );
    assert_eq!(installed_bundle_of(Path::new("vocara")), None);
}

/// A bundle Vocara could not replace is refused before anything is
/// downloaded, with a reason, instead of after Vocara has quit for the swap.
#[test]
fn a_bundle_this_user_cannot_replace_is_refused_up_front() {
    use std::os::unix::fs::PermissionsExt;
    let root_dir = tempfile::tempdir().unwrap();
    let apps = root_dir.path().join("Applications");
    let bundle = apps.join("vocara.app");
    std::fs::create_dir_all(bundle.join("Contents")).unwrap();
    assert!(replaceable(&bundle).is_ok());

    let translocated = root_dir
        .path()
        .join("private/var/folders/x/AppTranslocation/0A1B/d/vocara.app");
    std::fs::create_dir_all(&translocated).unwrap();
    let err = replaceable(&translocated).unwrap_err();
    assert!(err.contains("a temporary copy that macOS made"), "{err}");

    let missing = root_dir.path().join("Gone/vocara.app");
    let err = replaceable(&missing).unwrap_err();
    assert!(
        err.contains("cannot modify the folder Vocara is installed in"),
        "{err}"
    );

    if root() {
        eprintln!("skipped in part: root may write a read-only folder");
        return;
    }
    // The folder not writable: the helper's first `mv` fails.
    std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o555)).unwrap();
    let err = replaceable(&bundle).unwrap_err();
    std::fs::set_permissions(&apps, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(err.contains("cannot modify the folder"), "{err}");
    // The bundle not writable: it cannot be deleted once replaced.
    std::fs::set_permissions(&bundle, std::fs::Permissions::from_mode(0o555)).unwrap();
    let err = replaceable(&bundle).unwrap_err();
    std::fs::set_permissions(&bundle, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert!(err.contains("cannot modify Vocara\u{2019}s app"), "{err}");
}

/// The app on an image is the folder itself: a link — verified at its
/// target, then copied from wherever it pointed by then — is refused.
#[test]
fn the_app_on_an_image_is_a_folder_not_a_link() {
    let dir = tempfile::tempdir().unwrap();
    let real = dir.path().join("real");
    std::fs::create_dir_all(real.join("vocara.app/Contents")).unwrap();
    assert_eq!(app_on_image(&real), Ok(real.join("vocara.app")));
    let linked = dir.path().join("linked");
    std::fs::create_dir_all(&linked).unwrap();
    std::os::unix::fs::symlink(real.join("vocara.app"), linked.join("vocara.app")).unwrap();
    assert!(app_on_image(&linked)
        .unwrap_err()
        .contains("not an app folder"));
    let file = dir.path().join("file");
    std::fs::create_dir_all(&file).unwrap();
    std::fs::write(file.join("vocara.app"), "not a bundle").unwrap();
    assert!(app_on_image(&file)
        .unwrap_err()
        .contains("not an app folder"));
    assert!(app_on_image(&dir.path().join("empty"))
        .unwrap_err()
        .contains("no vocara.app"));
}

// ------------------------------------------------------------ hdiutil

/// What `hdiutil attach -plist` prints for an HFS+ image (release.yml makes
/// Vocara's with `-fs HFS+`), its tabs aside: the volume's entity first,
/// the whole disk's after it.
const HFS_ATTACH_PLIST: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>system-entities</key>
  <array>
    <dict>
      <key>content-hint</key>
      <string>Apple_HFS</string>
      <key>dev-entry</key>
      <string>/dev/disk12s1</string>
      <key>mount-point</key>
      <string>/Volumes/Vocara &amp; &lt;Test&gt;</string>
      <key>potentially-mountable</key>
      <true/>
      <key>unmapped-content-hint</key>
      <string>48465300-0000-11AA-AA11-00306543ECAC</string>
      <key>volume-kind</key>
      <string>hfs</string>
    </dict>
    <dict>
      <key>content-hint</key>
      <string>GUID_partition_scheme</string>
      <key>dev-entry</key>
      <string>/dev/disk12</string>
      <key>potentially-mountable</key>
      <false/>
      <key>unmapped-content-hint</key>
      <string>GUID_partition_scheme</string>
    </dict>
  </array>
</dict>
</plist>
"#;

/// An `hdiutil attach -plist` document of `entities`, each a list of string
/// fields written as XML text.
fn attach_plist(entities: &[&[(&str, &str)]]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n\
         <dict>\n<key>system-entities</key>\n<array>\n",
    );
    for fields in entities {
        xml.push_str("<dict>\n");
        for (key, value) in *fields {
            xml.push_str(&format!("<key>{key}</key>\n<string>{value}</string>\n"));
        }
        xml.push_str("<key>potentially-mountable</key>\n<true/>\n</dict>\n");
    }
    xml.push_str("</array>\n</dict>\n</plist>\n");
    xml
}

/// The update volume is read from `hdiutil`'s property list: the first
/// entity with a mount point (and a device) — its name's escapes decoded,
/// and whole even where it holds the tabs and newlines that cut the text
/// output's columns.
#[test]
fn the_update_volume_is_read_from_hdiutils_plist() {
    let volume = |mount_point: &str| Some(PathBuf::from(mount_point));
    assert_eq!(
        parse_attach_plist(HFS_ATTACH_PLIST),
        volume("/Volumes/Vocara & <Test>")
    );
    // APFS: the volume on a container disk listed after the image's.
    let apfs = attach_plist(&[
        &[("dev-entry", "/dev/disk12")],
        &[
            ("content-hint", "Apple_APFS"),
            ("dev-entry", "/dev/disk12s1"),
        ],
        &[
            ("dev-entry", "/dev/disk14s1"),
            ("mount-point", "/Volumes/Vocara"),
            ("volume-kind", "apfs"),
        ],
        &[("dev-entry", "/dev/disk14")],
    ]);
    assert_eq!(parse_attach_plist(&apfs), volume("/Volumes/Vocara"));
    // A hostile volume name: escapes, a tab, a newline and what reads like
    // another mount and device in the text output — one path here.
    let crafted = attach_plist(&[&[
        ("dev-entry", "/dev/disk5s1"),
        (
            "mount-point",
            "/Volumes/&#x56;ocara\t/Volumes/Evil\n/dev/disk1&#33;",
        ),
    ]]);
    assert_eq!(
        parse_attach_plist(&crafted),
        volume("/Volumes/Vocara\t/Volumes/Evil\n/dev/disk1!")
    );
    // Markup in a name is text, never structure.
    let markup = attach_plist(&[&[
        ("dev-entry", "/dev/disk6s1"),
        (
            "mount-point",
            "/Volumes/a&lt;/string&gt;&lt;key&gt;mount-point&lt;/key&gt;&lt;string&gt;/etc",
        ),
    ]]);
    assert_eq!(
        parse_attach_plist(&markup),
        volume("/Volumes/a</string><key>mount-point</key><string>/etc")
    );
    // No volume: nothing mounted, a relative mount point, a device that is
    // not one, the old text output, a list cut short, a tag that does not
    // close its own, an unknown escape, trailing junk.
    let unmounted = attach_plist(&[&[("dev-entry", "/dev/disk4")]]);
    let relative = attach_plist(&[&[("dev-entry", "/dev/disk4s1"), ("mount-point", "Volumes/V")]]);
    let deviceless = attach_plist(&[&[("dev-entry", "disk4s1"), ("mount-point", "/Volumes/V")]]);
    let unclosed = apfs.replace("</key>", "</string>");
    let unknown = crafted.replace("&#33;", "&bang;");
    let trailing = format!("{HFS_ATTACH_PLIST}<plist/>");
    for xml in [
        unmounted.as_str(),
        relative.as_str(),
        deviceless.as_str(),
        "/dev/disk4s1\tApple_HFS\t/Volumes/Vocara\n",
        &HFS_ATTACH_PLIST[..HFS_ATTACH_PLIST.len() / 2],
        unclosed.as_str(),
        unknown.as_str(),
        trailing.as_str(),
        "",
    ] {
        assert_eq!(parse_attach_plist(xml), None, "{xml}");
    }
}

/// An `hdiutil info -plist` document listing `images`, each the path it was
/// attached by and the device nodes of its entities, in order.
fn info_plist(images: &[(&str, &[&str])]) -> String {
    let mut xml = String::from(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\">\n<dict>\n\
         <key>framework</key>\n<string>683.100.3</string>\n<key>images</key>\n<array>\n",
    );
    for (path, nodes) in images {
        xml.push_str(&format!(
            "<dict>\n<key>autodiskmount</key>\n<false/>\n<key>blockcount</key>\n\
             <integer>40960</integer>\n<key>image-path</key>\n<string>{path}</string>\n\
             <key>system-entities</key>\n<array>\n"
        ));
        for node in *nodes {
            xml.push_str(&format!(
                "<dict>\n<key>content-hint</key>\n<string>Apple_HFS</string>\n\
                 <key>dev-entry</key>\n<string>{node}</string>\n</dict>\n"
            ));
        }
        xml.push_str("</array>\n</dict>\n");
    }
    xml.push_str("</array>\n</dict>\n</plist>\n");
    xml
}

/// The update image is found in `hdiutil info` by the file it was attached
/// from, never by a device node: listed, it is its first whole disk;
/// not listed, it is detached, whatever disk now has the number it had.
#[test]
fn the_update_image_is_found_in_hdiutil_info_by_its_file() {
    let ours = Path::new(
        "/Users/me/Library/Application Support/com.rutatang.vocara/updates/dl-1-0/Vocara-9.9.9.dmg",
    );
    let disk = |node: &str| Some(Some(PathBuf::from(node)));
    let apfs: &[&str] = &[
        "/dev/disk12",
        "/dev/disk12s1",
        "/dev/disk14",
        "/dev/disk14s1",
    ];
    let listed = info_plist(&[
        ("/Library/Other.dmg", &["/dev/disk4", "/dev/disk4s1"]),
        (&ours.to_string_lossy(), apfs),
    ]);
    assert_eq!(parse_info_plist(&listed, ours), disk("/dev/disk12"));
    // Ejected by someone else, and its number taken by another image.
    let reused = info_plist(&[("/Users/me/Other.dmg", apfs)]);
    assert_eq!(parse_info_plist(&reused, ours), Some(None));
    // Nothing attached at all, however `hdiutil` says it.
    let none = info_plist(&[]);
    assert_eq!(parse_info_plist(&none, ours), Some(None));
    let empty = none.replace("<array>\n</array>", "<array/>");
    assert_eq!(parse_info_plist(&empty, ours), Some(None));
    let absent = "<plist version=\"1.0\">\n<dict>\n<key>framework</key>\n\
                  <string>683</string>\n</dict>\n</plist>\n";
    assert_eq!(parse_info_plist(absent, ours), Some(None));
    // No whole disk listed: any node of the image detaches it.
    let partial = info_plist(&[(&ours.to_string_lossy(), &["/dev/disk9s1"])]);
    assert_eq!(parse_info_plist(&partial, ours), disk("/dev/disk9s1"));

    // Attached by another spelling of the same file: through a symlinked
    // directory.
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("real")).unwrap();
    let file = dir.path().join("real/Vocara.dmg");
    std::fs::write(&file, b"image").unwrap();
    std::os::unix::fs::symlink(dir.path().join("real"), dir.path().join("link")).unwrap();
    let file = file.canonicalize().unwrap();
    let spelled = dir.path().join("link/Vocara.dmg");
    let linked = info_plist(&[(&spelled.to_string_lossy(), &["/dev/disk7"])]);
    assert_eq!(parse_info_plist(&linked, &file), disk("/dev/disk7"));
    // An exact entry is looked for in the whole list before any other
    // entry's path is resolved.
    let both = info_plist(&[
        (&spelled.to_string_lossy(), &["/dev/disk7"]),
        (&file.to_string_lossy(), &["/dev/disk8"]),
    ]);
    assert_eq!(parse_info_plist(&both, &file), disk("/dev/disk8"));
    // Another name is another file, even one linked to it.
    std::os::unix::fs::symlink(&file, dir.path().join("Other.dmg")).unwrap();
    let other = info_plist(&[(
        &dir.path().join("Other.dmg").to_string_lossy(),
        &["/dev/disk9"],
    )]);
    assert_eq!(parse_info_plist(&other, &file), Some(None));

    // Not what `hdiutil info` prints: cut short, `images` not a list, our
    // entry without its entities or without a disk.
    let not_a_list = absent.replace("</dict>", "<key>images</key>\n<string>no</string>\n</dict>");
    let entityless = info_plist(&[(&ours.to_string_lossy(), &[])])
        .replace("<key>system-entities</key>\n<array>\n</array>\n", "");
    let diskless = info_plist(&[(&ours.to_string_lossy(), &[])]);
    for xml in [
        &listed[..listed.len() / 2],
        not_a_list.as_str(),
        entityless.as_str(),
        diskless.as_str(),
    ] {
        assert_eq!(parse_info_plist(xml, ours), None, "{xml}");
    }
}

// ------------------------------------------------------------- the swap

#[test]
fn quoting_keeps_every_byte_as_written() {
    assert_eq!(
        quote(b"/Applications/vocara.app"),
        b"'/Applications/vocara.app'"
    );
    assert_eq!(quote(b"/a b/c"), b"'/a b/c'");
    assert_eq!(quote(b"it's"), b"'it'\\''s'");
    assert_eq!(quote(b""), b"''");
    // What the shell reads back is the word, whatever it holds.
    for word in [
        "it's \"odd\" $HOME `id` & ; \\ \n !",
        "''''",
        "$(touch /tmp/x)",
    ] {
        let echoed = Command::new("/bin/sh")
            .arg("-c")
            .arg(OsString::from_vec(
                [b"printf %s ".as_slice(), &quote(word.as_bytes())].concat(),
            ))
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&echoed.stdout), word);
    }
}

const UPDATES: &str = "/Users/me/Library/Application Support/com.rutatang.vocara/updates";

/// The script of a swap of `target`, whose places are named as the note
/// names them.
fn script_for(target: &Path) -> OsString {
    let updates = Path::new(UPDATES);
    let places = SwapPlaces::of(updates, "1-0", target.to_path_buf());
    swap_script(&SwapPlan {
        pid: 4242,
        staging: &updates.join("stage-1-0"),
        places: &places,
        exe: &target.join("Contents/MacOS/vocara"),
        log: &updates.join(INSTALL_LOG),
        failed_marker: &updates.join(INSTALL_FAILED_MARKER),
        opener: Path::new(OPENER),
        wait_ticks: EXIT_WAIT_TICKS,
    })
}

/// The helper's text: its PATH pinned, every tool by absolute path, every
/// path single-quoted, the wait bounded, and no file it runs from.
#[test]
fn the_swap_script_pins_its_tools_and_quotes_every_path() {
    let script = script_for(Path::new("/Applications/vocara.app"));
    let script = script.into_string().unwrap();
    assert!(script.starts_with("set -u\nPATH=/usr/bin:/bin:/usr/sbin:/sbin\nexport PATH\n"));
    assert!(!script.starts_with("#!"), "an argument, never a file");
    for line in [
        "TARGET='/Applications/vocara.app'\n",
        "NEW='/Applications/vocara.app.new-1-0'\n",
        "PREVIOUS='/Applications/vocara.app.bak-1-0'\n",
        "EXE='/Applications/vocara.app/Contents/MacOS/vocara'\n",
        "STAGING='/Users/me/Library/Application Support/com.rutatang.vocara/updates/stage-1-0'\n",
        "OPENER='/usr/bin/open'\n",
        "while kill -0 4242 2>/dev/null; do\n",
        &format!("if [ \"$i\" -ge {EXIT_WAIT_TICKS} ]; then\n"),
        "fail \"Vocara did not quit, so the update was not applied\"\n",
        "\n\"$EXE\" --exchange-with \"$NEW\" 2>>\"$LOG\"\n",
        "if ! /bin/mv \"$NEW\" \"$TARGET\" 2>>\"$LOG\"; then\n",
        "fail \"couldn\u{2019}t put the new version in place; the previous version was restored\"\n",
    ] {
        assert!(script.contains(line), "missing {line:?} in\n{script}");
    }
    // Every command that changes files is named by its absolute path.
    for bare in [" rm ", " mv ", " sleep ", "\nrm ", "\nmv "] {
        assert!(!script.contains(bare), "{bare:?} in\n{script}");
    }
    assert!(
        script.matches("/bin/rm -rf \"$STAGING\"").count() >= 4,
        "{script}"
    );
    // Three minutes, past the quit guard's longest wait.
    assert!(
        u64::from(EXIT_WAIT_TICKS) * 100 > crate::quit_request::REPEAT_WINDOW.as_millis() as u64,
    );
}

/// A path no UTF-8 can spell still reaches the script as its own bytes.
#[test]
fn the_swap_script_keeps_a_paths_bytes() {
    let odd = PathBuf::from(std::ffi::OsStr::from_bytes(b"/Applications/voc\xffara.app"));
    let script = script_for(&odd);
    let bytes = script.as_bytes();
    for wanted in [
        b"TARGET='/Applications/voc\xffara.app'\n".as_slice(),
        b"NEW='/Applications/voc\xffara.app.new-1-0'\n",
    ] {
        assert!(bytes.windows(wanted.len()).any(|w| w == wanted));
    }
}

/// Writes an executable shell script, from a process of its own: written
/// here, it would for a moment be open in whatever another test's thread
/// starts just then, and what is open for writing cannot be run.
fn write_script(path: &Path, body: &str) {
    let written = Command::new("/bin/sh")
        .args([
            "-c",
            "printf '%s\\n' '#!/bin/sh' \"$1\" > \"$0\" && chmod 755 \"$0\"",
        ])
        .args([path.as_os_str(), body.as_ref()])
        .status()
        .unwrap();
    assert!(written.success());
}

/// The drive, as far as the swap asks it to keep anything: each flush, with
/// the version in the installed app's place at the time.
#[derive(Default)]
struct Drive {
    flushed: std::sync::Mutex<Vec<(PathBuf, Option<String>)>>,
    target: PathBuf,
    /// Whether a whole folder's flush fails, and whether an entry's does.
    fails: bool,
    fails_entries: bool,
}

impl Drive {
    fn note(&self, path: &Path) {
        let mut flushed = self.flushed.lock().unwrap();
        flushed.push((path.to_path_buf(), version_of(&self.target)));
    }
}

impl DurableFs for Drive {
    fn try_fsync_dir(&self, path: &Path) -> std::io::Result<()> {
        if self.fails_entries {
            return Err(std::io::Error::from_raw_os_error(libc::EIO));
        }
        self.note(path);
        Ok(())
    }

    fn fsync_tree(&self, dir: &Path) -> std::io::Result<()> {
        assert_eq!(version_of(dir).as_deref(), Some("new"), "whole by then");
        self.note(dir);
        if self.fails {
            return Err(std::io::ErrorKind::StorageFull.into());
        }
        Ok(())
    }
}

fn version_of(app: &Path) -> Option<String> {
    std::fs::read_to_string(app.join("Contents/version")).ok()
}

/// A private fixture for running a real swap: an installed app, a staged
/// update, and a recorder standing in for `open`.
pub(super) struct SwapFixture {
    _dir: tempfile::TempDir,
    root: PathBuf,
    updates: PathBuf,
    target: PathBuf,
    staging: PathBuf,
    staged: PathBuf,
    opener: PathBuf,
    copier: PathBuf,
    /// Stands in for the installed app's binary ([`exchange_if_asked`]).
    exe: PathBuf,
    /// Why the copy beside the app is refused as it is made.
    refused: Option<String>,
    drive: Drive,
}

impl SwapFixture {
    pub(super) fn new(name: &str) -> SwapFixture {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join(name);
        let target = root.join("Applications/vocara.app");
        std::fs::create_dir_all(target.join("Contents")).unwrap();
        std::fs::write(target.join("Contents/version"), "old").unwrap();
        let updates = root.join("updates");
        let staging = updates.join("stage-1-0");
        let staged = staging.join("vocara.app");
        std::fs::create_dir_all(staged.join("Contents")).unwrap();
        std::fs::write(staged.join("Contents/version"), "new").unwrap();
        let opener = root.join("opener.sh");
        write_script(
            &opener,
            "printf '%s\\n' \"$@\" >> \"$(dirname \"$0\")/opened.txt\"",
        );
        // `ditto` where there is one; elsewhere a copy that behaves as it
        // does for a folder copied to a new name.
        let copier = if Path::new(COPIER).exists() {
            PathBuf::from(COPIER)
        } else {
            let copier = root.join("ditto.sh");
            write_script(&copier, "exec /bin/cp -R \"$1\" \"$2\"");
            copier
        };
        // The binary's step in three, noted beside it, for a new version that
        // is as it should be. (The real binary makes its own in
        // `vocara_app/tests/update_exchange.rs`.)
        let exe = root.join("vocara.sh");
        write_script(
            &exe,
            "[ \"$1\" = --exchange-with ] && [ -d \"$2\" ] || exit 1\n\
             app=${2%.new-1-0}\n\
             /bin/mv \"$app\" \"$2.x\" 2>/dev/null || exit 3\n\
             /bin/mv \"$2\" \"$app\" && /bin/mv \"$2.x\" \"$2\" || exit 9\n\
             printf '%s\\n' \"$2\" >> \"$(dirname \"$0\")/exchanged.txt\"",
        );
        let drive = Drive {
            target: target.clone(),
            ..Drive::default()
        };
        SwapFixture {
            _dir: dir,
            root,
            updates,
            target,
            staging,
            staged,
            opener,
            copier,
            exe,
            refused: None,
            drive,
        }
    }

    /// The installed app is on a volume that cannot exchange two folders.
    fn on_a_volume_without_exchange(self) -> SwapFixture {
        self.with_binary("echo 'Operation not supported' >&2\nexit 3")
    }

    /// The installed app's binary does `body` instead of the exchange. `$0`
    /// of the one that makes it is `$EXCHANGE`.
    fn with_binary(mut self, body: &str) -> SwapFixture {
        let exe = self.root.join("other.sh");
        write_script(
            &exe,
            &format!("EXCHANGE=\"$(dirname \"$0\")/vocara.sh\"\n{body}"),
        );
        self.exe = exe;
        self
    }

    /// The new versions that were exchanged with the installed app.
    fn exchanged(&self) -> String {
        std::fs::read_to_string(self.root.join("exchanged.txt")).unwrap_or_default()
    }

    /// Starts the swap for a Vocara of `pid`.
    fn start(&self, pid: u32, clear_to_swap: bool) -> Result<SwapHelper, String> {
        let swap = Swap {
            pid,
            staged_app: &self.staged,
            staging: &self.staging,
            target: &self.target,
            exe: &self.exe,
            updates: &self.updates,
            opener: &self.opener,
            copier: &self.copier,
        };
        let verify = |copy: &Path| {
            assert_eq!(*copy, self.root.join("Applications/vocara.app.new-1-0"));
            assert_eq!(version_of(copy).as_deref(), Some("new"), "whole by then");
            self.refused.clone().map_or(Ok(()), Err)
        };
        start_swap(&swap, &self.drive, &verify, &|| clear_to_swap)
    }

    /// Runs the whole swap for a Vocara that has exited, returning its
    /// helper's exit status.
    fn swap(&self) -> std::process::ExitStatus {
        ended(self.start(exited(), true).unwrap().helper)
    }

    /// Runs the helper's script alone, the new version beside the app as
    /// `start_swap` puts it, for `pid`, which it waits for `ticks` long.
    fn run_script(&self, pid: u32, ticks: u32) -> std::process::ExitStatus {
        let places =
            SwapPlaces::claim(&self.updates, &self.staging, &self.target, &self.drive).unwrap();
        copy_beside(&self.staged, &places.new, &self.copier, &self.drive).unwrap();
        self.close_applications();
        ended(
            spawn_swap_helper(&SwapPlan {
                pid,
                staging: &self.staging,
                places: &places,
                exe: &self.exe,
                log: &self.updates.join(INSTALL_LOG),
                failed_marker: &self.updates.join(INSTALL_FAILED_MARKER),
                opener: &self.opener,
                wait_ticks: ticks,
            })
            .unwrap(),
        )
    }

    /// For [`Self::run_script`] of a fixture named "closed": nobody may move
    /// anything in the installed app's folder.
    fn close_applications(&self) {
        use std::os::unix::fs::PermissionsExt;
        if self.root.ends_with("closed") {
            let closed = std::fs::Permissions::from_mode(0o555);
            std::fs::set_permissions(self.target.parent().unwrap(), closed).unwrap();
        }
    }

    fn version(&self) -> Option<String> {
        version_of(&self.target)
    }

    fn opened(&self) -> String {
        std::fs::read_to_string(self.root.join("opened.txt")).unwrap_or_default()
    }

    fn failure(&self) -> Option<String> {
        std::fs::read_to_string(self.updates.join(INSTALL_FAILED_MARKER)).ok()
    }

    fn log(&self) -> String {
        std::fs::read_to_string(self.updates.join(INSTALL_LOG)).unwrap_or_default()
    }

    /// The versions of what is beside the app, by the end of their names.
    fn beside(&self) -> Vec<(String, Option<String>)> {
        let mut beside: Vec<_> = std::fs::read_dir(self.target.parent().unwrap())
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|path| *path != self.target)
            .map(|path| {
                let name = path.file_name().unwrap().to_string_lossy().into_owned();
                (
                    name.trim_start_matches("vocara.app.").to_string(),
                    version_of(&path),
                )
            })
            .collect();
        beside.sort();
        beside
    }

    /// Whether the note of what the swap put beside the app is there.
    fn noted(&self) -> bool {
        self.updates.join("swap-1-0").exists()
    }
}

impl Drop for SwapFixture {
    fn drop(&mut self) {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(
            self.target.parent().unwrap(),
            std::fs::Permissions::from_mode(0o755),
        );
    }
}

/// The id of a process that is gone.
fn exited() -> u32 {
    let mut child = Command::new("/usr/bin/true").spawn().unwrap();
    let id = child.id();
    child.wait().unwrap();
    id
}

/// The helper's exit status, once it ends.
fn ended(mut helper: Child) -> std::process::ExitStatus {
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || tx.send(helper.wait()));
    // A hang detector, not a speed bound: macOS assesses the fixture's
    // fresh scripts the first time they run, which on a busy runner
    // takes seconds.
    rx.recv_timeout(std::time::Duration::from_secs(90))
        .expect("the swap script hung")
        .unwrap()
}

fn beside(what: &str, version: &str) -> (String, Option<String>) {
    (format!("{what}-1-0"), Some(version.to_string()))
}

/// The happy path, executed for real: the new bundle replaces the old, the
/// staging directory is gone, and the NEW app is opened, which then clears
/// the previous one away. What a power cut may find is on the drive before
/// anything counts on it: the note before the copy, the copy before the
/// swap, and the swap before the previous version goes.
#[test]
fn a_swap_installs_the_staged_copy_and_relaunches_it() {
    let fx = SwapFixture::new("ok");
    assert!(fx.swap().success(), "{}", fx.log());
    assert_eq!(fx.version().as_deref(), Some("new"));
    assert!(!fx.staging.exists(), "the staging directory must be pruned");
    assert_eq!(fx.failure(), None);
    assert_eq!(fx.opened(), format!("{}\n", fx.target.display()));
    assert!(fx.log().contains("installed"), "{}", fx.log());
    // Asked of the app itself, which makes it in one step.
    assert_eq!(fx.exchanged(), format!("{}.new-1-0\n", fx.target.display()));
    // Until the new one has started, and so can.
    assert_eq!(fx.beside(), [beside("bak", "old")]);

    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!(fx.beside(), []);
    assert!(!fx.noted());
    assert_eq!(fx.version().as_deref(), Some("new"));
    let old = || Some("old".to_string());
    assert_eq!(
        *fx.drive.flushed.lock().unwrap(),
        [
            (fx.updates.clone(), old()),
            (fx.root.join("Applications/vocara.app.new-1-0"), old()),
            (fx.root.join("Applications"), Some("new".to_string())),
        ]
    );
}

/// Where the two versions cannot change places in one step, two renames do
/// the same.
#[test]
fn a_volume_that_cannot_exchange_two_folders_gets_two_renames() {
    let fx = SwapFixture::new("renames").on_a_volume_without_exchange();
    assert!(fx.swap().success(), "{}", fx.log());
    assert_eq!(fx.version().as_deref(), Some("new"));
    assert_eq!(fx.beside(), [beside("bak", "old")]);
    assert_eq!(fx.exchanged(), "");
    assert!(!fx.staging.exists());
    assert_eq!(fx.failure(), None);
    assert_eq!(fx.opened(), format!("{}\n", fx.target.display()));
    let log = fx.log();
    assert!(log.contains("Operation not supported"), "{log}");
    assert!(log.contains("two renames"), "{log}");
}

/// A new version the binary refuses, right before the swap, is not installed
/// by the renames either: it goes, and the previous one is opened, which says
/// so. The same when the binary ends before it could look, or did nothing.
#[test]
fn a_new_version_that_is_not_verified_again_is_not_installed() {
    for (name, body, logged) in [
        (
            "refused",
            "echo 'the new version was refused: its signature' >&2\nexit 1",
            "its signature",
        ),
        ("crashed", "kill -SEGV $$", "status 139"),
        ("missing", "exec /nonexistent/vocara", "status 12"),
        ("idle", "exit 0", ""),
    ] {
        let fx = SwapFixture::new(name).with_binary(body);
        assert!(!fx.swap().success(), "{name}");
        assert_eq!(fx.version().as_deref(), Some("old"), "{name}");
        assert_eq!(fx.beside(), [], "{name}");
        assert!(!fx.staging.exists(), "{name}");
        assert_eq!(fx.opened(), format!("{}\n", fx.target.display()), "{name}");
        assert_eq!(
            fx.failure().as_deref(),
            Some(
                "the new version couldn\u{2019}t be verified again right before the swap, so it \
                 was not installed\n"
            ),
            "{name}"
        );
        let log = fx.log();
        assert!(log.contains(logged), "{name}: {log}");
        assert!(!log.contains(" installed "), "{name}: {log}");
    }
}

/// The two did change places, whatever the binary's end says: that is what is
/// logged and told, and the new version stays in and is opened.
#[test]
fn a_swap_that_was_made_counts_however_the_binary_ended() {
    for (name, end) in [("crashed", "kill -SEGV $$"), ("wrong", "exit 3")] {
        let fx = SwapFixture::new(name).with_binary(&format!("\"$EXCHANGE\" \"$@\"\n{end}"));
        assert!(fx.swap().success(), "{name}: {}", fx.log());
        assert_eq!(fx.version().as_deref(), Some("new"), "{name}");
        assert_eq!(fx.beside(), [beside("bak", "old")], "{name}");
        assert_eq!(fx.failure(), None, "{name}");
        assert_eq!(fx.opened(), format!("{}\n", fx.target.display()), "{name}");
        assert!(fx.log().contains(" installed "), "{name}: {}", fx.log());
        assert!(!fx.log().contains("two renames"), "{name}: {}", fx.log());
    }
}

/// The installed app was taken away while the helper waited: no new version
/// comes in its place, unverified and unasked for.
#[test]
fn an_app_taken_away_meanwhile_gets_no_other_in_its_place() {
    let mut fx = SwapFixture::new("away");
    // In the app, as the binary is, and gone with it.
    fx.exe = fx.target.join("Contents/vocara");
    std::fs::rename(&fx.target, fx.root.join("Trash")).unwrap();
    assert!(!fx.run_script(exited(), 50).success());
    assert_eq!(fx.version(), None);
    assert_eq!(fx.beside(), []);
    assert!(fx.failure().is_some_and(|f| f.contains("not installed")));
}

/// The previous version is the only one on the drive for certain until the
/// swap is there too: with a drive that fails to flush it, it stays, and goes
/// at a later launch.
#[test]
fn the_previous_version_stays_while_the_drive_fails_to_flush_the_swap() {
    let mut fx = SwapFixture::new("flush");
    assert!(fx.swap().success(), "{}", fx.log());
    fx.drive.fails_entries = true;
    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!(fx.beside(), [beside("bak", "old")]);
    assert!(fx.noted());

    fx.drive.fails_entries = false;
    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));
}

/// The binary exchanges the app it is in, and only with what a swap put
/// beside that: it does nothing for any other path it is handed.
#[test]
fn the_binary_swaps_only_its_own_app_with_an_update_of_it() {
    let fx = SwapFixture::new("own");
    let exe = fx.target.join("Contents/MacOS/vocara");
    let places = SwapPlaces::claim(&fx.updates, &fx.staging, &fx.target, &fx.drive).unwrap();
    let beside = |end: &str| fx.root.join(format!("Applications/vocara.app{end}"));
    for other in [
        beside(".bak-1-0"),
        beside(".new-1"),
        beside("-new-1-0"),
        beside(".new-1-0/Contents"),
        fx.root.join("Applications/other.app.new-1-0"),
        fx.staged.clone(),
        PathBuf::new(),
    ] {
        if !other.as_os_str().is_empty() {
            std::fs::create_dir_all(&other).unwrap();
        }
        let err = exchange_with(&exe, &other, &|_, _| Ok(())).unwrap_err();
        let NotExchanged::Refused(err) = err else {
            panic!("{err:?}")
        };
        assert!(err.contains("no update of this app"), "{err}");
        assert_eq!(fx.version().as_deref(), Some("old"), "{}", other.display());
    }
    let bare = Path::new("/usr/bin/vocara");
    assert!(exchange_with(bare, &places.new, &|_, _| Ok(())).is_err());

    // A link in its place, which would be verified where it points and moved.
    std::fs::remove_dir_all(&places.new).unwrap();
    std::os::unix::fs::symlink(&fx.staged, &places.new).unwrap();
    let linked = exchange_with(&exe, &places.new, &|_, _| Ok(()));
    assert!(
        matches!(linked, Err(NotExchanged::Refused(_))),
        "{linked:?}"
    );
    assert_eq!(fx.version().as_deref(), Some("old"));
    std::fs::remove_file(&places.new).unwrap();

    std::fs::create_dir_all(places.new.join("Contents")).unwrap();
    std::fs::write(places.new.join("Contents/version"), "new").unwrap();
    // Verified against the app it is to replace, before anything moves.
    let unverified = exchange_with(&exe, &places.new, &|new, target| {
        assert_eq!((new, target), (&*places.new, &*fx.target));
        assert_eq!(version_of(new).as_deref(), Some("new"));
        Err("its signature is invalid".to_string())
    });
    let refused = NotExchanged::Refused("its signature is invalid".to_string());
    assert_eq!(unverified, Err(refused));
    assert_eq!(fx.version().as_deref(), Some("old"));

    // Verified, and only the exchange fails: the renames may follow.
    let gone = fx.root.join("Gone/vocara.app");
    let beside_gone = fx.root.join("Gone/vocara.app.new-1-0");
    std::fs::create_dir_all(&beside_gone).unwrap();
    let gone = gone.join("Contents/MacOS/vocara");
    let failed = exchange_with(&gone, &beside_gone, &|_, _| Ok(()));
    assert!(matches!(failed, Err(NotExchanged::Failed(_))), "{failed:?}");

    exchange_with(&exe, &places.new, &|_, _| Ok(())).unwrap();
    assert_eq!(fx.version().as_deref(), Some("new"));
    assert_eq!(version_of(&places.new).as_deref(), Some("old"));
}

/// Every path reaches the script single-quoted: an install and a staging
/// directory whose names hold a single quote, a double quote, `$`,
/// backticks and spaces still swap, nothing in a name is expanded or run,
/// and the app is reopened by its exact name.
#[test]
fn paths_with_quotes_and_shell_characters_swap_as_named() {
    let fx = SwapFixture::new("it's \"odd\" $HOME `id` & ;");
    assert!(fx.swap().success(), "{}", fx.log());
    assert_eq!(fx.version().as_deref(), Some("new"));
    assert!(!fx.staging.exists());
    assert_eq!(fx.failure(), None);
    assert_eq!(
        fx.opened(),
        format!("{}\n", fx.target.display()),
        "the opener must get the path as one argument, verbatim"
    );
    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!(fx.beside(), []);
}

/// A copy that fails, or does not reach the drive, or is not the update that
/// was staged, or an update canceled after it, is over while Vocara still
/// runs: no helper starts, and nothing is left beside the app.
#[test]
fn a_swap_that_cannot_start_says_why_and_leaves_nothing() {
    let mut fx = SwapFixture::new("copy");
    let half = fx.root.join("half-ditto.sh");
    write_script(
        &half,
        "/bin/mkdir -p \"$2/Contents\"\necho 'No space left on device' >&2\nexit 1",
    );
    let whole = std::mem::replace(&mut fx.copier, half);
    let err = fx.start(exited(), true).unwrap_err();
    assert_eq!(
        err,
        "couldn\u{2019}t copy the new version into place: No space left on device"
    );
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));

    fx.copier = whole;
    fx.drive.fails = true;
    let err = fx.start(exited(), true).unwrap_err();
    assert!(err.contains("copy the new version into place"), "{err}");
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));

    fx.drive.fails = false;
    fx.drive.fails_entries = true;
    let err = fx.start(exited(), true).unwrap_err();
    assert!(err.contains("prepare the update"), "{err}");
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));

    fx.drive.fails_entries = false;
    fx.refused = Some("the update\u{2019}s signature is invalid".to_string());
    let err = fx.start(exited(), true).unwrap_err();
    assert!(err.contains("signature is invalid"), "{err}");
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));

    fx.refused = None;
    let err = fx.start(exited(), false).unwrap_err();
    assert!(err.contains("canceled"), "{err}");
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));
    assert_eq!(fx.version().as_deref(), Some("old"));
    assert_eq!(fx.opened(), "");
}

/// Vocara is cut short in the middle of the copy (a power cut, a crash):
/// the installed app still opens, and a later launch clears the half copy
/// away, once the staging directory of the swap is gone.
#[test]
fn a_swap_cut_short_in_the_copy_leaves_the_app_whole_and_no_litter_for_good() {
    let fx = SwapFixture::new("cut");
    let places = SwapPlaces::claim(&fx.updates, &fx.staging, &fx.target, &fx.drive).unwrap();
    std::fs::create_dir_all(places.new.join("Contents")).unwrap();
    assert_eq!(fx.version().as_deref(), Some("old"));

    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!(fx.beside(), [("new-1-0".to_string(), None)], "still at it");

    std::fs::remove_dir_all(&fx.staging).unwrap();
    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));
    assert_eq!(fx.version().as_deref(), Some("old"));
}

/// Only what a swap noted goes: an app the user keeps under such a name
/// stays, and so does everything while no app is in the installed one's
/// place, which a cut between the two renames of a volume that cannot
/// exchange them leaves so.
#[test]
fn only_what_a_swap_put_beside_the_app_is_cleared_away() {
    let fx = SwapFixture::new("theirs");
    let applications = fx.target.parent().unwrap();
    for name in ["vocara.app.bak-7-0", "vocara.app.bak-1", "vocara.app.new"] {
        std::fs::create_dir_all(applications.join(name)).unwrap();
    }
    assert!(fx.swap().success(), "{}", fx.log());
    std::fs::rename(&fx.target, applications.join("vocara.app.new-1-0")).unwrap();
    let all = fx.beside();
    assert_eq!(all.len(), 5, "{all:?}");
    clear_finished_swaps(&fx.updates, &fx.drive);
    assert_eq!(fx.beside(), all, "no app: these are all there is of it");

    std::fs::create_dir_all(&fx.target).unwrap();
    clear_finished_swaps(&fx.updates, &fx.drive);
    let left: Vec<String> = fx.beside().into_iter().map(|(name, _)| name).collect();
    assert_eq!(left, ["bak-1", "bak-7-0", "new"]);

    // Nor is such an app written over, or taken for the swap's own.
    std::fs::create_dir_all(&fx.staging).unwrap();
    std::fs::create_dir_all(applications.join("vocara.app.new-1-0")).unwrap();
    let err = fx.start(exited(), true).unwrap_err();
    assert!(err.contains("vocara.app.new-1-0 is in the"), "{err}");
    assert!(applications.join("vocara.app.new-1-0").exists());
}

/// The new version cannot take the app's place: the previous one goes back,
/// is RELAUNCHED (Vocara already quit for this), and the reason is left for
/// it to report.
#[test]
fn a_failed_swap_restores_and_relaunches_the_previous_version() {
    let fx = SwapFixture::new("gone").on_a_volume_without_exchange();
    let places = SwapPlaces::claim(&fx.updates, &fx.staging, &fx.target, &fx.drive).unwrap();
    // Nothing at `new` to rename.
    let helper = spawn_swap_helper(&SwapPlan {
        pid: exited(),
        staging: &fx.staging,
        places: &places,
        exe: &fx.exe,
        log: &fx.updates.join(INSTALL_LOG),
        failed_marker: &fx.updates.join(INSTALL_FAILED_MARKER),
        opener: &fx.opener,
        wait_ticks: 50,
    });
    assert!(!ended(helper.unwrap()).success());
    assert_eq!(fx.version().as_deref(), Some("old"));
    assert_eq!(fx.beside(), []);
    assert!(!fx.staging.exists());
    assert_eq!(fx.opened(), format!("{}\n", fx.target.display()));
    // As Home's banner shows it, the curly apostrophe through the shell.
    assert_eq!(
        fx.failure().as_deref(),
        Some("couldn\u{2019}t put the new version in place; the previous version was restored\n")
    );
    // The log says why: mv's own complaint about what it cannot find.
    let log = fx.log();
    assert!(
        log.lines()
            .any(|l| l.contains("vocara.app.new-1-0") && !l.contains("update failed")),
        "{log}"
    );
}

/// The installed app cannot even be moved aside: nothing changes, the old
/// app is relaunched and the reason is recorded.
#[test]
fn an_unmovable_install_is_left_alone_and_relaunched() {
    if root() {
        eprintln!("skipped: root may move out of a read-only folder");
        return;
    }
    let fx = SwapFixture::new("closed");
    assert!(!fx.run_script(exited(), 50).success());
    assert_eq!(fx.version().as_deref(), Some("old"));
    assert!(!fx.staging.exists());
    assert_eq!(fx.opened(), format!("{}\n", fx.target.display()));
    assert!(fx
        .failure()
        .is_some_and(|f| f.contains("nothing was changed")));
    let log = fx.log();
    assert!(
        log.contains("mv") && log.contains("ermission denied"),
        "mv's own error reaches the log: {log}"
    );
}

/// A Vocara that never exits is never swapped out from under itself, no
/// second copy is opened next to it, and the new one goes.
#[test]
fn a_vocara_that_does_not_quit_is_not_swapped() {
    let fx = SwapFixture::new("alive");
    assert!(!fx.run_script(std::process::id(), 3).success());
    assert_eq!(fx.version().as_deref(), Some("old"));
    assert_eq!(
        fx.opened(),
        "",
        "nothing may be opened next to a running Vocara"
    );
    assert!(!fx.staging.exists());
    assert_eq!(fx.beside(), []);
    assert!(fx.failure().is_some_and(|f| f.contains("did not quit")));
}

/// Called off while Vocara runs, the helper swaps nothing when it exits
/// after all, and leaves nothing.
#[test]
fn a_swap_called_off_ends_its_helper_and_leaves_nothing() {
    let fx = SwapFixture::new("off");
    // The Vocara it waits for: it goes with the pipe it reads, a failed
    // test's too.
    let mut vocara = Command::new("/bin/cat")
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    let helper = fx.start(vocara.id(), true).unwrap();
    assert_eq!(fx.beside(), [beside("new", "new")]);
    let pid = helper.helper.id();
    std::fs::write(fx.updates.join(INSTALL_FAILED_MARKER), "did not quit").unwrap();
    helper.call_off();
    // SAFETY: signal 0 sends nothing; it asks whether the process exists.
    let there = unsafe { libc::kill(pid as libc::pid_t, 0) } == 0;
    assert!(!there, "nobody waits for Vocara any more");
    drop(vocara.stdin.take());
    vocara.wait().unwrap();
    assert_eq!(fx.version().as_deref(), Some("old"));
    assert_eq!((fx.beside(), fx.noted()), (vec![], false));
    assert!(!fx.staging.exists());
    assert_eq!((fx.failure(), fx.opened()), (None, String::new()));
}

/// The vectors of an update that the Lean model computed
/// (`verification/vectors/replace_app.json`, theorems in
/// `verification/VocaraVerify/Replace.lean`).
fn lean_vectors(what: &str) -> Vec<serde_json::Value> {
    let path = format!(
        "{}/../../verification/vectors/replace_app.json",
        env!("CARGO_MANIFEST_DIR")
    );
    let text = std::fs::read_to_string(&path).unwrap_or_else(|e| panic!("{path}: {e}"));
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    all[what].as_array().unwrap().clone()
}

/// The folder that the app is installed in and the one of the updates, as
/// the model has them.
struct Folder {
    dir: tempfile::TempDir,
    updates: PathBuf,
    places: SwapPlaces,
}

impl Folder {
    /// [code] is how the model writes it: the app, the new version and the
    /// previous one beside it, the note, the staged one.
    fn new(code: &str) -> Folder {
        let dir = tempfile::tempdir().unwrap();
        let updates = dir.path().join("updates");
        let target = dir.path().join("Applications/vocara.app");
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::create_dir_all(&updates).unwrap();
        let folder = Folder {
            places: SwapPlaces::of(&updates, "1-0", target),
            updates,
            dir,
        };
        for (path, body) in folder.bodies().into_iter().zip(code.chars()) {
            if body == '-' {
                continue;
            }
            std::fs::create_dir_all(path.join("Contents")).unwrap();
            let version = match body {
                'o' => "old",
                'n' => "new",
                _ => continue,
            };
            std::fs::write(path.join("Contents/version"), version).unwrap();
        }
        if &code[3..4] == "+" {
            let target = folder.places.target.as_os_str().as_bytes();
            std::fs::write(folder.updates.join("swap-1-0"), target).unwrap();
        }
        if &code[4..] == "+" {
            std::fs::create_dir(folder.staging()).unwrap();
        }
        assert_eq!(folder.code(), code);
        folder
    }

    fn bodies(&self) -> [&Path; 3] {
        [&self.places.target, &self.places.new, &self.places.previous]
    }

    fn staging(&self) -> PathBuf {
        self.updates.join("stage-1-0")
    }

    fn code(&self) -> String {
        let body = |path: &Path| match version_of(path).as_deref() {
            Some("old") => 'o',
            Some("new") => 'n',
            None if path.exists() => 'h',
            None => '-',
            other => panic!("{other:?}"),
        };
        let there = |path: PathBuf| if path.exists() { '+' } else { '-' };
        let mut code: String = self.bodies().map(body).iter().collect();
        code.push(there(self.updates.join("swap-1-0")));
        code.push(there(self.staging()));
        code
    }

    fn clear(&self, flushes: bool) {
        let drive = Drive {
            fails_entries: !flushes,
            ..Drive::default()
        };
        clear_finished_swaps(&self.updates, &drive);
    }
}

/// Stand-ins for `mv`, `rm` and the installed app's binary that do the
/// same, count what was done, and end the helper after as many steps as the
/// file `end-after` says. They run in the folder of the case.
struct Tools {
    dir: tempfile::TempDir,
}

impl Tools {
    fn new() -> Tools {
        let tools = Tools {
            dir: tempfile::tempdir().unwrap(),
        };
        let step = "echo done >> steps\n\
                    [ \"$(grep -c done steps)\" -ne \"$(cat end-after)\" ] || kill -9 $PPID\n";
        write_script(
            &tools.path("mv"),
            &format!(
                "case \"$1 $2\" in *' '*.bak-1-0) step=aside;; *.bak-1-0' '*) step=back;; \
                 *) step=in;; esac\n\
                 [ ! -e \"no-$step\" ] && /bin/mv \"$1\" \"$2\" || exit 1\n{step}"
            ),
        );
        write_script(
            &tools.path("rm"),
            &format!("/bin/rm \"$@\" || exit 1\n{step}"),
        );
        write_script(
            &tools.path("binary"),
            &format!(
                "[ \"$1\" = --exchange-with ] || exit 9\n\
                 if [ -e exchanges ]; then\n\
                 /bin/mv \"${{2%.new-1-0}}\" \"$2.x\" && /bin/mv \"$2\" \"${{2%.new-1-0}}\" && \
                 /bin/mv \"$2.x\" \"$2\" || exit 9\n{step}fi\n\
                 exit \"$(cat status)\""
            ),
        );
        tools
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    /// The helper's script on [folder], which goes as [case] says, ended
    /// after [end_after] of its steps.
    fn run(&self, folder: &Folder, case: &serde_json::Value, end_after: usize) {
        let root = folder.dir.path();
        std::fs::write(root.join("end-after"), end_after.to_string()).unwrap();
        std::fs::write(root.join("status"), case["status"].to_string()).unwrap();
        for (file, there) in [
            ("exchanges", case["exchanged"] == true),
            ("no-aside", case["aside"] == false),
            ("no-in", case["in"] == false),
            ("no-back", case["back"] == false),
        ] {
            if there {
                std::fs::write(root.join(file), "").unwrap();
            }
        }
        let quits = case["quits"] == true;
        let script = swap_script(&SwapPlan {
            pid: if quits { exited() } else { std::process::id() },
            staging: &folder.staging(),
            places: &folder.places,
            exe: &self.path("binary"),
            log: &folder.updates.join(INSTALL_LOG),
            failed_marker: &folder.updates.join(INSTALL_FAILED_MARKER),
            opener: Path::new("/usr/bin/true"),
            wait_ticks: if quits { 100 } else { 1 },
        });
        let mut script = script.into_string().unwrap();
        for tool in ["mv", "rm"] {
            let real = format!("/bin/{tool} ");
            assert!(script.contains(&real));
            script = script.replace(&real, &format!("{} ", self.path(tool).display()));
        }
        let helper = Command::new("/bin/bash")
            .args(["-c", &script])
            .current_dir(root)
            .spawn()
            .unwrap();
        ended(helper);
    }
}

/// The helper's real script, ended after each of its steps, leaves what the
/// proved model says; the launch after it clears away what that says, and
/// nothing while the staged app is there or the drive fails to flush.
#[test]
fn the_swap_script_goes_as_the_lean_model_says_wherever_it_ends() {
    let tools = Tools::new();
    for case in lean_vectors("scripts") {
        let states = case["states"].as_array().unwrap();
        for (i, state) in states.iter().enumerate() {
            let folder = Folder::new("on-++");
            tools.run(&folder, &case, i + 1);
            assert_eq!(folder.code(), *state, "after step {}: {case}", i + 1);

            folder.clear(true);
            if folder.staging().exists() {
                assert_eq!(folder.code(), *state, "the staged app is there: {case}");
                std::fs::remove_dir(folder.staging()).unwrap();
            }
            let folder = Folder::new(&folder.code());
            folder.clear(false);
            folder.clear(true);
            assert_eq!(folder.code(), case["cleared"][i], "{case}");
        }
        // And by itself.
        let folder = Folder::new("on-++");
        tools.run(&folder, &case, 0);
        assert_eq!(folder.code(), *states.last().unwrap(), "{case}");
    }
}

#[test]
fn what_an_update_left_is_cleared_away_as_the_lean_model_says() {
    let cases = lean_vectors("clearings");
    assert_eq!(cases.len(), 3 * 4 * 4 * 2 * 2 * 2);
    for case in cases {
        let folder = Folder::new(case[0].as_str().unwrap());
        folder.clear(case[1] == true);
        assert_eq!(folder.code(), case[2], "{case}");
    }
}

#[test]
fn an_update_is_accepted_and_exchanged_as_the_lean_model_says() {
    for case in lean_vectors("upgrades") {
        let accepted = ensure_upgrade(case[0].as_str().unwrap(), case[1].as_str().unwrap());
        assert_eq!(accepted.ok().as_deref(), case[2].as_str(), "{case}");
    }
    for case in lean_vectors("exchanges") {
        let folder = Folder::new("on-++");
        let exe = folder.places.target.join("Contents/MacOS/vocara");
        let made = exchange_with(&exe, &folder.places.new, &|_, _| {
            (case[0] == true).then_some(()).ok_or("no".to_string())
        });
        let after = if case[1] == true { "no-++" } else { "on-++" };
        assert_eq!(folder.code(), after, "{case}");
        assert_eq!(made.is_ok(), case[2] == 0, "{case}");
    }
}
