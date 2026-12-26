//! The files that may hold `unsafe` code are the ones listed here, each with what needed it, what
//! was ruled out and whether Miri reaches it. Any other file that holds it fails the test, and so
//! does a listed file that no longer does: the list is the review surface, so it stays as narrow as
//! it says it is.
//!
//! The `bohio` crate denies `unsafe_code` for the whole crate (`[lints.rust]`); every module that
//! needs none forbids it at its top, and a listed file allows it. `platform/mod.rs` and `platform/gui/mod.rs`
//! only deny, because listed files are their children.
//!
//! The scan reads the source text, so `unsafe` that a macro generates is outside it: the plugin crates' exported
//! entry symbols (`providers!`, guatiao's macro) are such code, and are guatiao's to review.

#![forbid(unsafe_code)]

use std::fs;
use std::path::{Path, PathBuf};

/// One file that holds `unsafe`.
struct Allowed {
    /// Workspace-relative path.
    file: &'static str,
    /// What needed `unsafe`, and what was ruled out.
    reason: &'static str,
    /// Whether Miri runs this file's `unsafe`, and why not when it does not. Miri is run locally
    /// on a pinned nightly (`cargo +nightly miri test`); a file Miri cannot reach is covered by a
    /// native test on each platform it builds for, which the entry names.
    miri: &'static str,
}

const ALLOWED: &[Allowed] = &[
    Allowed {
        file: "crates/bohio/src/platform/guard.rs",
        reason: "ending a program's process group, and a shell's session, when the host dies \
                 without ending it (Unix): a guardian process, made with fork (between the child's \
                 fork and exec for an exec program; right after the start for a shell), reads a \
                 pipe only the host holds the write end of and signals the group or session on \
                 end-of-file. Ruled out: PR_SET_PDEATHSIG and procctl(PROC_PDEATHSIG_CTL) signal \
                 only the child they are set on, never its descendants (measured: the child died \
                 and its own child lived on), and macOS has neither; a terminal's hangup reaches \
                 only a shell's foreground group (measured on Debian's dash: a background job \
                 survived); a kqueue watcher or a supervisor process needs the same fork and a \
                 program to run it; no maintained crate makes a guardian. std's `pre_exec` is \
                 itself unsafe, and rustix offers no fork. The same file's `join_cgroup` writes \
                 `0` to an open `cgroup.procs` between fork and exec, so a program starts inside \
                 its cgroup (std has no CLONE_INTO_CGROUP), and its `own_terminal` makes a \
                 shell's child a session leader with the pty slave as its controlling terminal \
                 (setsid and TIOCSCTTY, both safe in rustix, but only a `pre_exec` runs them in \
                 the child after std has made the slave its standard streams). Ruled out: \
                 portable-pty opens the pty and then sets close-on-exec in a second call, so a \
                 program another thread starts in between holds the terminal; std's Command has \
                 no controlling-terminal option",
        miri: "not reachable: Miri does not run fork, waitpid, close_range or /proc; covered by \
               the host-death tests of tests/link.rs, which SIGKILL `serve` and look for the exec \
               and shell trees, and by src/platform/guard_tests.rs, which kills hosts at each step of a \
               start and looks for what is left",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/windows.rs",
        reason: "the Windows desktop's input and session: SendInput with the virtual \
                 desktop flags (so a display left of or above the main one is reachable), the session \
                 and input-desktop queries (ProcessIdToSessionId, WTSQuerySessionInformationW, \
                 OpenInputDesktop and GetUserObjectInformationW, whose name tells the secure desktop \
                 of the lock screen and an elevation prompt from the person's own), and the monitor list \
                 and DPI awareness. The windows crate exposes each as an unsafe function. Ruled out: enigo 0.6.1 \
                 maps an absolute move on Windows to the main display only (win_impl.rs, its own \
                 TODO), so a point on another display is unreachable; xcap and \
                 win-desktop-duplication capture and send no input; no maintained crate answers whether the \
                 input desktop is the secure one",
        miri: "not reachable: every unsafe call is a Win32 call, which Miri does not run; the \
                 translation of events and the session's meaning are pure \
                 and tested on every platform (platform/gui/input.rs, session.rs); the calls are \
                 covered by tests/gui_windows.rs against a probe window the test makes",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/windows_clipboard.rs",
        reason: "the Windows clipboard: opening it, its formats, and the movable global blocks its \
                 content is in (GetClipboardData, GlobalLock, SetClipboardData). The windows crate \
                 exposes each as an unsafe function. Ruled out: arboard's Windows backend is \
                 clipboard-win, another crate and its dependencies built here for calls whose every \
                 pointer is a local or the clipboard's own block, and arboard gives no RTF, no list \
                 of what is held, no mark of a private copy and no size before the content",
        miri: "not reachable: every unsafe call is a Win32 call, which Miri does not run; what the \
                 blocks hold is pure and tested on every platform (platform/gui/clipping.rs, \
                 session.rs); the calls are covered by the file's own test on the clipboard of \
                 another window station",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/windows_sound.rs",
        reason: "what a Windows computer plays, captured from the default output device (WASAPI loopback). \
                 The windows crate exposes each call as an unsafe function, and a piece of sound is a \
                 pointer into the device's buffer. Ruled out: cpal and wasapi are crates of their own \
                 with their own unsafe code for the dozen calls made here, and cpal brings ALSA's C \
                 library to Linux",
        miri: "not reachable: every unsafe call is a COM call, which Miri does not run; what is kept and \
                 dropped of the sound is pure and tested on every platform (platform/gui/heard.rs)",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/windows_capture.rs",
        reason: "capturing the Windows screen: DXGI Desktop Duplication (an output's duplication, its \
                 frames copied through a Direct3D 11 staging texture and mapped to read) and GDI \
                 (BitBlt of the screen into a DIB section). The windows crate exposes the COM calls \
                 and the mapped pointer as unsafe. Ruled out: xcap captures with GDI unless built \
                 with Windows.Graphics.Capture (which draws a border round what it captures), and on \
                 Linux it pulls the portal and PipeWire stack into every platform's lock; \
                 win-desktop-duplication and windows-capture capture only (no GDI fallback, no rotation \
                 or session handling) over the same calls, with a second set of bindings beside the \
                 windows crate this file needs anyway; no maintained crate does both duplication and \
                 the GDI fallback",
        miri: "not reachable: every unsafe call is a COM or GDI call on the display adapter, which \
                 Miri does not run; covered by tests/gui_windows.rs, which captures a probe window's \
                 own region through DXGI and through GDI and compares it with the pixels it painted",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/macos.rs",
        reason: "the macOS desktop's capture and display list: ScreenCaptureKit's SCShareableContent, \
                 SCContentFilter, SCStreamConfiguration and SCScreenshotManager (Objective-C methods \
                 that objc2-screen-capture-kit declares as unsafe functions, called with completion \
                 blocks), the pixels of a CGImage read through its data provider, the session \
                 dictionary's values, and the active display list (a buffer the system fills). Ruled \
                 out: the screencapturekit crate, the one safe binding, builds a Swift bridge and its \
                 apple-metal dependency's bridge needs the macOS 26 SDK (measured: every version from \
                 6.1.0 to 11.1.2 fails to build on Xcode 16.4 with `cannot find MTLTensorDescriptor`), \
                 so a macOS 15 runner or box cannot build the node; xcap calls CGWindowListCreateImage, \
                 deprecated since macOS 14; enigo and arboard capture nothing. Input and the pasteboard \
                 are safe code over enigo and arboard",
        miri: "not reachable: every unsafe call is an Objective-C or Core Graphics call, which Miri does \
               not run; the display list, the key table, the session's meaning, the pixel layout and \
               the point arithmetic are pure and tested on every platform (platform/gui/mac_rules.rs), \
               and the calls are covered by tests/gui_macos.rs on macOS",
    },
    Allowed {
        file: "crates/bohio/src/platform/gui/macos_sound.rs",
        reason: "what a Mac plays, captured by ScreenCaptureKit (SCStream): Objective-C methods that \
                 objc2-screen-capture-kit declares as unsafe functions, a class of our own that takes \
                 the pieces, and the bytes of each copied out of a CMBlockBuffer into a buffer of its \
                 length. Ruled out: cpal captures a Mac's output only through an aggregate device with \
                 a permission of its own",
        miri: "not reachable: every unsafe call is an Objective-C or Core Media call, which Miri does \
               not run; the samples (platform/gui/mac_rules.rs) and what is kept of them \
               (platform/gui/heard.rs) are pure and tested on every platform, and the calls are \
               covered by tests/gui_macos.rs on macOS",
    },
    Allowed {
        file: "crates/bohio/src/platform/winfs.rs",
        reason: "Windows filesystem calls on a name inside a directory handle (NtCreateFile with \
                 RootDirectory and FILE_OPEN_REPARSE_POINT, then SetFileInformationByHandle with \
                 FileDispositionInfoEx and FileRenameInfoEx, FSCTL_GET_REPARSE_POINT and \
                 FSCTL_SET_REPARSE_POINT, GetFileInformationByHandleEx to list): make a directory, \
                 remove (a tree too), rename that refuses an existing target in the call itself, \
                 read and make a link, set the read-only attribute and list, so a directory swapped \
                 for a junction between two calls cannot redirect the one running and no path is \
                 built. Ruled out: cap-std and cap-primitives open each parent by handle but then \
                 turn it into a path (GetFinalPathNameByHandleW) and call std on the path joined \
                 with the name, and drop the handle first to remove a tree; std has no call that \
                 takes a directory handle; cap-primitives' own NtCreateFile wrapper is private; no \
                 maintained crate wraps the NT calls over handles (ntapi and windows-sys give the \
                 bindings only), and the bindings are already a dependency",
        miri: "not reachable: every unsafe call is a Win32 or NT call, which Miri does not run; the \
               buffers it passes and reads are built and parsed by platform/winfs_layout.rs, which \
               holds no unsafe and is tested on every platform; covered by tests/fs.rs, tests/treeops.rs and tests/fs_swap_windows.rs (a directory \
               swapped for a junction while the calls run) on Windows",
    },
    Allowed {
        file: "crates/bohio/src/platform/winacl.rs",
        reason: "reading who owns a file or directory and which accounts its access list allows \
                 (GetNamedSecurityInfoW, GetAclInformation, GetAce, ConvertSidToStringSidW, and the \
                 process token's account), and replacing a file while keeping the replaced file's own \
                 access list (ReplaceFileW). Ruled out: std has no call for either; the access check \
                 used to start a PowerShell for each path (about 200 ms each, found through the \
                 node's own SystemRoot variable), which is the safe alternative this replaces; \
                 std::fs::rename and coqui_peer's replace give the new file its folder's inherited \
                 list; no maintained crate reads a security descriptor without a larger tree of \
                 Windows bindings, and windows-sys is already a dependency",
        miri: "not reachable: every unsafe call is a Win32 security call, which Miri does not run; \
               covered by the ownership tests, which read the access lists of files and directories \
               the test makes (icacls sets them) and check the PowerShell-free path starts no \
               process, on Windows",
    },
    Allowed {
        file: "crates/bohio/src/platform/winproc.rs",
        reason: "starting a process on Windows with a handle list and a job list (CreateProcessW, \
             STARTUPINFOEX, PROC_THREAD_ATTRIBUTE_HANDLE_LIST and PROC_THREAD_ATTRIBUTE_JOB_LIST), so \
             a child holds only its three standard streams and starts inside its job object, with no \
             moment in which a process it starts is outside the tree: std's Command inherits every \
             inheritable handle, and TcpStream::try_clone makes inheritable sockets, which a killed \
             child resets. Ruled out: std offers the handle-list attribute only on nightly \
             (raw_attribute) and no job list; portable-pty starts its child without inheriting \
             handles but cannot start a pipe-only process and offers no job; assigning the job after \
             the start leaves the window the job list closes; no maintained crate wraps a handle \
             list or a job list over pipes. It also starts a shell's process on a pseudo-console \
             (CreatePseudoConsole, ResizePseudoConsole, ClosePseudoConsole and \
             PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE) in the same call as its job, with handle \
             inheritance off: portable-pty offers no job and starts the process before the job holds \
             it, which left a window in which a process the shell started was outside the tree. It \
             asks whether the host has a console (GetConsoleProcessList) and sends \
             CTRL_BREAK_EVENT to a child's group (GenerateConsoleCtrlEvent): neither std nor a \
             maintained crate wraps console events",

        miri: "not reachable: every unsafe call is a Win32 call (CreateProcessW, pseudo-console, handle and \
           attribute list functions), which Miri does not run; covered by tests/exec.rs, tests/shell.rs \
           and platform/inherit_tests.rs on Windows",
    },
];

/// Whether `line` holds the keyword `unsafe` outside a comment and a one-line string.
fn holds_unsafe_keyword(line: &str) -> bool {
    let code = line.split("//").next().unwrap_or("");
    code.match_indices("unsafe").any(|(at, _)| {
        let before = code[..at].chars().next_back();
        let after = code[at + "unsafe".len()..].chars().next();
        !before.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"')
            && !after.is_some_and(|c| c.is_alphanumeric() || c == '_' || c == '"')
    })
}

/// Whether `source` holds an `unsafe` block, function, impl or trait outside comments and strings of
/// one line; `unsafe_code` (the lint) is not one.
fn holds_unsafe(source: &str) -> bool {
    source.lines().any(holds_unsafe_keyword)
}

/// The lines (1-based) of `unsafe` that no `// SAFETY:` comment or `# Safety` section precedes: the
/// comment lines directly above the line, or above the statement it is in, are read.
fn without_safety_comment(source: &str) -> Vec<usize> {
    let lines: Vec<&str> = source.lines().collect();
    let mut missing = Vec::new();
    for (index, line) in lines.iter().enumerate() {
        if !holds_unsafe_keyword(line) {
            continue;
        }
        // A comment may sit above the statement an `unsafe` block is the end of.
        let mut at = index;
        let mut documented = false;
        loop {
            let mut above = at;
            while above > 0 {
                let text = lines[above - 1].trim_start();
                if text.starts_with("//") || text.starts_with("#[") {
                    documented |= text.contains("SAFETY:") || text.contains("# Safety");
                    above -= 1;
                } else {
                    break;
                }
            }
            if documented {
                break;
            }
            // A line that continues a statement (it does not start one) is searched upward once more.
            let previous = if above > 0 {
                lines[above - 1].trim_end()
            } else {
                ""
            };
            if above > 0
                && !(previous.ends_with(';')
                    || previous.ends_with('{')
                    || previous.ends_with('}')
                    || previous.is_empty())
            {
                at = above - 1;
                continue;
            }
            break;
        }
        if !documented {
            missing.push(index + 1);
        }
    }
    missing
}

/// Whether a source file lifts the `unsafe_code` lint in any spelling: `allow(unsafe_code)`, `allow(unsafe_code, reason = ..)`,
/// `expect(unsafe_code)`, alone or inside `cfg_attr`. A comment does not.
fn lifts_unsafe_lint(source: &str) -> bool {
    source.lines().any(|line| {
        let line = line.trim_start();
        !line.starts_with("//")
            && ["allow(unsafe_code", "expect(unsafe_code"]
                .iter()
                .any(|lift| line.contains(lift))
    })
}

fn rust_files(dir: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if name != "target" && name != ".git" {
                rust_files(&path, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn relative(root: &Path, file: &Path) -> String {
    file.strip_prefix(root)
        .expect("under the workspace")
        .to_string_lossy()
        .replace('\\', "/")
        .trim_start_matches("./")
        .to_owned()
}

#[test]
fn the_detector_sees_unsafe_and_nothing_else() {
    assert!(holds_unsafe("fn f() { unsafe { g() } }"));
    assert!(holds_unsafe("unsafe fn f() {}"));
    assert!(holds_unsafe("    unsafe impl Send for X {}"));
    assert!(!holds_unsafe("#![forbid(unsafe_code)]"));
    assert!(!holds_unsafe("// an unsafe block would go here"));
    assert!(!holds_unsafe("let a = \"unsafe\";"));
    assert!(!holds_unsafe("fn not_unsafe_at_all() {}"));
}

#[test]
fn the_lint_lift_is_seen_in_every_spelling() {
    for lifted in [
        "#![allow(unsafe_code)]",
        "#![allow(unsafe_code, reason = \"a call\")]",
        "#![expect(unsafe_code)]",
        "#![cfg_attr(windows, allow(unsafe_code))]",
    ] {
        assert!(lifts_unsafe_lint(lifted), "{lifted}");
    }
    assert!(!lifts_unsafe_lint("#![forbid(unsafe_code)]"));
    assert!(!lifts_unsafe_lint("#![deny(unsafe_code)]"));
    assert!(!lifts_unsafe_lint(
        "// #![allow(unsafe_code)] would lift it"
    ));
}

#[test]
fn the_safety_check_wants_a_comment_above_each_unsafe() {
    let documented = "fn f() {\n    // SAFETY: a valid pointer.\n    let a = unsafe { g() };\n}\n";
    assert!(without_safety_comment(documented).is_empty());
    let above_statement =
        "fn f() {\n    // SAFETY: valid.\n    let ok = foo(\n        unsafe { g() },\n    );\n}\n";
    assert!(without_safety_comment(above_statement).is_empty());
    let section =
        "/// Does it.\n///\n/// # Safety\n///\n/// A valid pointer.\npub unsafe fn f() {}\n";
    assert!(without_safety_comment(section).is_empty());
    let bare = "fn f() {\n    let a = unsafe { g() };\n}\n";
    assert_eq!(without_safety_comment(bare), vec![2]);
    let stale = "fn f() {\n    // SAFETY: of the first.\n    let a = unsafe { g() };\n    let b = unsafe { h() };\n}\n";
    assert_eq!(without_safety_comment(stale), vec![4]);
}

#[test]
fn only_the_listed_files_hold_unsafe_code() {
    let root = workspace();
    let mut files = Vec::new();
    rust_files(&root.join("crates"), &mut files);
    // Provider crates and the libraries that wrap them hold no unsafe either.
    rust_files(&root.join("providers"), &mut files);
    assert!(!files.is_empty(), "no source file was found");
    let this = Path::new(file!()).file_name().expect("a file name");
    let mut holding = Vec::new();
    let mut allowing = Vec::new();
    for file in files {
        if file.file_name() == Some(this) {
            continue;
        }
        let source = fs::read_to_string(&file).expect("a source file");
        if holds_unsafe(&source) {
            holding.push(relative(&root, &file));
        }
        if lifts_unsafe_lint(&source) {
            allowing.push(relative(&root, &file));
        }
    }
    holding.sort();
    allowing.sort();
    // Unix-only and Windows-only files are all scanned: the list names a file whatever the platform.
    let listed: Vec<String> = ALLOWED.iter().map(|entry| entry.file.to_owned()).collect();
    let unlisted: Vec<_> = holding
        .iter()
        .filter(|file| !listed.contains(file))
        .collect();
    let stale: Vec<_> = listed
        .iter()
        .filter(|file| !holding.contains(file))
        .collect();
    assert!(
        unlisted.is_empty(),
        "these files hold unsafe code and are not in ALLOWED (with the reason it was needed): {unlisted:?}"
    );
    assert!(
        stale.is_empty(),
        "these files are in ALLOWED and no longer hold unsafe code: {stale:?}"
    );
    let lifted: Vec<_> = allowing
        .iter()
        .filter(|file| !listed.contains(file))
        .collect();
    assert!(
        lifted.is_empty(),
        "these files lift the unsafe_code lint and are not in ALLOWED: {lifted:?}"
    );
    let unlifted: Vec<_> = listed
        .iter()
        .filter(|file| !allowing.contains(file))
        .collect();
    assert!(
        unlifted.is_empty(),
        "these listed files do not lift the unsafe_code lint, so the crate's deny stops them: {unlifted:?}"
    );
}

#[test]
fn every_listed_file_says_why_and_whether_miri_reaches_it() {
    for entry in ALLOWED {
        assert!(
            entry.reason.len() > 40 && entry.reason.contains("Ruled out"),
            "{}: the reason says what needed unsafe and what was ruled out",
            entry.file
        );
        assert!(
            entry.miri.len() > 20,
            "{}: the entry says whether Miri reaches the file, and why not when it does not",
            entry.file
        );
    }
}

#[test]
fn every_unsafe_in_a_listed_file_has_a_safety_comment() {
    let root = workspace();
    for entry in ALLOWED {
        let source = fs::read_to_string(root.join(entry.file)).expect("a listed file");
        let missing = without_safety_comment(&source);
        assert!(
            missing.is_empty(),
            "{}: unsafe at lines {missing:?} has no `// SAFETY:` comment above it",
            entry.file
        );
    }
}

/// The modules that only deny `unsafe_code`, because listed files are their children; every other file of
/// such a module's directory forbids it unless it is listed. Paths are relative to `crates/bohio/src`.
const DENY_ONLY_PARENTS: &[&str] = &["platform/mod.rs", "platform/gui/mod.rs"];

#[test]
fn every_module_but_the_listed_ones_forbids_unsafe() {
    // The crate denies unsafe_code; each top-level module, and each file of a directory whose module only
    // denies it, forbids it, so a later `allow` in them cannot lift it. A file deeper inside a forbidding
    // module is covered by that module.
    let root = workspace().join("crates/bohio/src");
    let mut missing = Vec::new();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    for file in files {
        let name = relative(&root, &file);
        let listed = ALLOWED
            .iter()
            .any(|entry| entry.file == format!("crates/bohio/src/{name}"));
        let depth = name.matches('/').count();
        let directory = name.rsplit_once('/').map_or("", |(directory, _)| directory);
        let top = depth == 0 || (depth == 1 && name.ends_with("/mod.rs"));
        let governed = DENY_ONLY_PARENTS.contains(&format!("{directory}/mod.rs").as_str());
        if !(top || governed)
            || listed
            || name == "lib.rs"
            || DENY_ONLY_PARENTS.contains(&name.as_str())
        {
            continue;
        }
        let source = fs::read_to_string(&file).expect("a source file");
        if !source.contains("#![forbid(unsafe_code)]") {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "these modules hold no unsafe and do not forbid it: {missing:?}"
    );
}

#[test]
fn the_modules_that_only_deny_are_the_ones_with_listed_children() {
    let root = workspace().join("crates/bohio/src");
    for parent in DENY_ONLY_PARENTS {
        let directory = parent.trim_end_matches("mod.rs");
        let has_listed_child = ALLOWED.iter().any(|entry| {
            entry
                .file
                .strip_prefix(&format!("crates/bohio/src/{directory}"))
                .is_some_and(|rest| !rest.contains('/'))
        });
        assert!(
            has_listed_child,
            "{parent} only denies unsafe_code and no file beside it is listed: it should forbid it"
        );
        assert!(root.join(parent).is_file(), "{parent} does not exist");
    }
}

#[test]
fn unsafe_marks_the_functions_with_a_caller_obligation_and_only_those() {
    // `close_all_but` and `close_range` close every descriptor of the process, which only a process that
    // ends right after may do; the others take numbers or live interfaces and promise nothing to their callers.
    let root = workspace().join("crates/bohio/src/platform");
    let guard = fs::read_to_string(root.join("guard.rs")).expect("guard.rs");
    for name in ["close_all_but", "close_range"] {
        assert!(
            guard.contains(&format!("\nunsafe fn {name}(")),
            "{name} closes descriptors the process may still own and must be an unsafe fn"
        );
    }
    for name in ["signal_session", "in_session"] {
        assert!(
            !guard.contains(&format!("unsafe fn {name}(")),
            "{name} has no precondition and must be a safe fn"
        );
    }
    let capture =
        fs::read_to_string(root.join("gui/windows_capture.rs")).expect("windows_capture.rs");
    assert!(
        !capture.contains("unsafe fn duplicate("),
        "duplicate has no precondition and must be a safe fn"
    );
}
