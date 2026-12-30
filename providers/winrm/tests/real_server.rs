// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Against a real server, over HTTP:
//!
//! ```text
//! BOHIO_WINRM_ADDRESS=host[:port] BOHIO_WINRM_USER=name BOHIO_WINRM_PASSWORD=... [BOHIO_WINRM_DOMAIN=...] \
//!     cargo test -p bohio-winrm --test real_server -- --ignored
//! ```
//!
//! The account signs in once per connection, and a refused password is sent once.

use std::time::{Duration, Instant};

use bohio_api::contract::ContractSettings;
use bohio_api::exec::{STDERR, STDOUT};
use bohio_api::guatiao::Secret;
use bohio_api::guatiao::library::Object;
use bohio_api::model::{ExecStart, TerminalExit, TerminalOpen};
use bohio_api::{ExecSource, Process, Terminal, TerminalSource};
use bohio_winrm::{Winrm, WinrmSettings};

/// How long anything on the server is waited for.
const LONG: Duration = Duration::from_secs(60);

fn variable(name: &str) -> String {
    std::env::var(name).unwrap_or_else(|_| panic!("set {name} to run this test"))
}

fn source() -> Winrm {
    let address = variable("BOHIO_WINRM_ADDRESS");
    let (host, port) = match address.rsplit_once(':') {
        Some((host, port)) if !host.contains(':') => (host, port.parse().ok()),
        _ => (address.as_str(), None),
    };
    let mut settings = WinrmSettings::new(host, &variable("BOHIO_WINRM_USER"));
    settings.port = port;
    settings.domain = std::env::var("BOHIO_WINRM_DOMAIN").ok();
    settings.password = Some(Secret::new(variable("BOHIO_WINRM_PASSWORD")));
    Winrm::try_from(settings).expect("the settings are accepted")
}

fn script(kind: &str, script: &str, stdin: bool) -> ExecStart {
    ExecStart {
        shell: Some(kind.to_owned()),
        script: Some(script.to_owned()),
        stdin,
        ..ExecStart::default()
    }
}

/// Both outputs and the end of `process`.
fn finish(process: &Object<dyn Process>) -> (Vec<u8>, Vec<u8>, TerminalExit) {
    let started = Instant::now();
    let mut outputs = [Vec::new(), Vec::new()];
    let mut ended = [false, false];
    let mut buffer = [0; 4096];
    while !(ended[0] && ended[1]) {
        assert!(started.elapsed() < LONG, "the program did not end");
        for (at, stream) in [STDOUT, STDERR].into_iter().enumerate() {
            if !ended[at] {
                let read = process.read(stream, &mut buffer, 100).expect("read");
                match usize::try_from(read) {
                    Ok(count) => outputs[at].extend_from_slice(&buffer[..count]),
                    Err(_) => ended[at] = true,
                }
            }
        }
    }
    let exit = process.wait(60_000).expect("wait").expect("it ended");
    let [out, err] = outputs;
    (out, err, exit)
}

fn start(source: &Winrm, request: ExecStart) -> Object<dyn Process> {
    source.start(request).expect("the program starts")
}

/// Reads until `needle` is in what arrived after `seen`, and returns it all.
fn read_until(terminal: &Object<dyn Terminal>, needle: &str) -> String {
    let started = Instant::now();
    let mut seen = Vec::new();
    let mut buffer = [0; 4096];
    while !String::from_utf8_lossy(&seen).contains(needle) {
        assert!(
            started.elapsed() < LONG,
            "{needle:?} never arrived: {:?}",
            String::from_utf8_lossy(&seen)
        );
        let read = terminal.read(&mut buffer, 100).expect("read");
        let count = usize::try_from(read).expect("the terminal goes on");
        seen.extend_from_slice(&buffer[..count]);
    }
    String::from_utf8_lossy(&seen).into_owned()
}

/// Waits for the terminal to say how it ended.
fn ended(terminal: &Object<dyn Terminal>) -> TerminalExit {
    let started = Instant::now();
    loop {
        if let Some(exit) = terminal.exit().expect("exit") {
            return exit;
        }
        assert!(started.elapsed() < LONG, "the terminal did not end");
        std::thread::sleep(Duration::from_millis(100));
    }
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn the_exec_contract() {
    bohio_api::contract::exec(
        &source(),
        &ExecStart {
            argv: ["cmd.exe", "/c", "echo bohio"].map(str::to_owned).to_vec(),
            ..ExecStart::default()
        },
        &ContractSettings::default(),
    );
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn the_terminal_contract() {
    let settings = ContractSettings {
        // Only the server can have put the two halves together.
        terminal_input: b"'bo' + 'hio'\r",
        terminal_output: Some(b"\nbohio"),
        terminal_output_wait: LONG,
        ..ContractSettings::default()
    };
    bohio_api::contract::terminal(&source(), TerminalOpen::default(), &settings);
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn streams_are_bytes_and_the_exit_code_is_the_programs() {
    let source = source();
    let all: Vec<u8> = (0..=255).collect();

    let writes = "$o = [Console]::OpenStandardOutput(); $b = [byte[]](0..255); $o.Write($b, 0, 256); $o.Flush(); \
                  [Console]::Error.Write('oops'); exit 7";
    let (out, err, exit) = finish(&start(&source, script("powershell", writes, false)));
    assert_eq!(out, all);
    assert_eq!(err, b"oops");
    assert_eq!(exit.code, Some(7));

    let accents = "$b = [Text.Encoding]::UTF8.GetBytes('año señor é'); \
                   [Console]::OpenStandardOutput().Write($b, 0, $b.Length)";
    let (out, _, _) = finish(&start(&source, script("powershell", accents, false)));
    assert_eq!(out, "año señor é".as_bytes());

    let copies = "[Console]::OpenStandardInput().CopyTo([Console]::OpenStandardOutput())";
    let process = start(&source, script("powershell", copies, true));
    for piece in all.chunks(100) {
        assert_eq!(process.write(piece).expect("write"), piece.len() as u64);
    }
    process.close_input().expect("close");
    let (out, _, exit) = finish(&process);
    assert_eq!(out, all);
    assert_eq!(exit.code, Some(0));
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn a_kill_ends_what_the_program_started() {
    let source = source();
    let starts = "$p = Start-Process ping.exe -ArgumentList '-n','300','127.0.0.1' -NoNewWindow -PassThru; \
                  [Console]::Out.WriteLine($p.Id); [Console]::Out.Flush(); Start-Sleep 300";
    let process = start(&source, script("powershell", starts, false));
    let started = Instant::now();
    let mut said = Vec::new();
    let mut buffer = [0; 256];
    while !said.contains(&b'\n') {
        assert!(started.elapsed() < LONG, "the child's id never came");
        let read = process.read(STDOUT, &mut buffer, 100).expect("read");
        said.extend_from_slice(&buffer[..usize::try_from(read).expect("it runs")]);
    }
    let child: u32 = String::from_utf8_lossy(&said)
        .lines()
        .next()
        .and_then(|line| line.trim().parse().ok())
        .expect("an id");
    let exit = process.kill().expect("kill");
    assert!(exit.signal.is_some() && exit.code.is_none(), "{exit:?}");
    let looks = format!("if (Get-Process -Id {child} -ErrorAction SilentlyContinue) {{ exit 1 }}");
    let (_, _, exit) = finish(&start(&source, script("powershell", &looks, false)));
    assert_eq!(exit.code, Some(0), "the child outlived its parent");
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn the_session_is_kept_and_a_command_is_stopped() {
    let source = source();
    let terminal = source.open(TerminalOpen::default()).expect("open");
    read_until(&terminal, ">");
    let kept = b"$x = 'ke' + 'pt'; function prompt { \"[$x]> \" }\r";
    terminal.write(kept).expect("write");
    read_until(&terminal, "[kept]> ");

    terminal.write(b"Start-Sleep 300\r").expect("write");
    read_until(&terminal, "\n");
    // Time for the command to be running on the server.
    std::thread::sleep(Duration::from_secs(3));
    terminal.write(b"\x03").expect("write");
    read_until(&terminal, "[kept]> ");
    terminal.write(b"'af' + 'ter'\r").expect("write");
    read_until(&terminal, "\nafter");

    terminal.write(b"exit 3\r").expect("write");
    assert_eq!(ended(&terminal).code, Some(3));
}

#[test]
#[ignore = "needs a real server: see the file's head"]
fn a_person_is_shown_colours_and_asked() {
    let source = source();
    let terminal = source
        .open(TerminalOpen {
            cols: 120,
            rows: 30,
            ..TerminalOpen::default()
        })
        .expect("a terminal");
    read_until(&terminal, "> ");
    terminal
        .write(b"Write-Host -ForegroundColor Green ('gr' + 'een')\r")
        .unwrap();
    let shown = read_until(&terminal, "green");
    assert!(shown.contains("\u{1b}["), "{shown:?}");

    // Asked in the terminal; what is typed for a secret is not shown.
    terminal
        .write(b"$s = Read-Host -AsSecureString 'word'\r")
        .unwrap();
    read_until(&terminal, "word: ");
    terminal.write(b"hunter\r").unwrap();
    let shown = read_until(&terminal, "> ");
    assert!(!shown.contains("hunter"), "{shown:?}");
    terminal
        .write(b"'n=' + [Net.NetworkCredential]::new('', $s).Password.Length\r")
        .unwrap();
    read_until(&terminal, "n=6");

    // Lines are taken until the parser has a whole command.
    terminal.write(b"foreach ($i in 1..3) {\r").unwrap();
    read_until(&terminal, ">> ");
    terminal.write(b"'i' + ($i * 7) }\r").unwrap();
    read_until(&terminal, "i21");

    // An error is shown in red, and the session goes on.
    terminal.write(b"Get-Item c:\\nothing-here\r").unwrap();
    let shown = read_until(&terminal, "nothing-here' ");
    assert!(shown.contains("\u{1b}["), "{shown:?}");
    terminal.write(b"exit 5\r").unwrap();
    assert_eq!(ended(&terminal).code, Some(5));
}
