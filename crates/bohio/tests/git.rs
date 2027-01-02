//! Git repositories of a host, served in-process over memory channels to a client that says what git would.

#![forbid(unsafe_code)]

mod support;

use std::path::Path;
use std::process::Command;

use bohio::config::ExecutionConfig;
use bohio::{Grant, Permission};
use bohio_client::Error;
use bohio_client::exec::Event;
use bohio_client::git::open;
use bohio_proto::ErrorCode;
use bohio_proto::git::{GitRequest, Service};
use bohio_proto::protocol;
use support::{Link, WAIT, git};

/// The folders of a host: `read`, `write` and one that is neither.
struct Host {
    folder: tempfile::TempDir,
}

impl Host {
    fn new() -> Self {
        let folder = tempfile::tempdir().expect("a folder");
        for name in ["read", "write", "other"] {
            std::fs::create_dir(folder.path().join(name)).expect("made");
        }
        Self { folder }
    }

    fn at(&self, path: &str) -> String {
        let path = self.folder.path().join(path);
        path.to_str().expect("text").to_owned()
    }

    fn grant(&self) -> Grant {
        Grant::allowing([Permission::Git])
            .with_git_read([self.at("read")])
            .with_git_write([self.at("write")])
    }

    /// A bare repository with one commit on `main`.
    fn repository(&self, path: &str) {
        let (at, work) = (self.at(path), self.at("work"));
        git::ok(
            None,
            &["init", "--quiet", "--bare", "--initial-branch=main", &at],
        );
        git::work(&work, "a.txt", b"a");
        git::ok(None, &["-C", &work, "push", "--quiet", &at, "main"]);
        std::fs::remove_dir_all(work).expect("removed");
    }

    fn link(&self) -> Link {
        Link::new(self.grant(), ExecutionConfig::default())
    }
}

/// What the host offers, read until `enough`, and then how it ends when nothing of it is wanted.
fn offered(link: &Link, request: &GitRequest, enough: &str) -> Result<String, Error> {
    let served = open(link, request, WAIT)?;
    let mut said = Vec::new();
    while !String::from_utf8_lossy(&said).contains(enough) {
        match served.next(WAIT)?.expect("it goes on") {
            Event::Stdout(bytes) => said.extend(bytes),
            Event::Exit(exit) => panic!("{exit:?} after {said:?}"),
            _ => {}
        }
    }
    served.write_stdin(b"0000")?;
    served.finish_stdin()?;
    while let Some(event) = served.next(WAIT)? {
        if let Event::Exit(exit) = event {
            assert_eq!(exit.code, Some(0));
            break;
        }
    }
    Ok(String::from_utf8_lossy(&said).into_owned())
}

fn refused(link: &Link, service: Service, path: &str) -> ErrorCode {
    match offered(link, &GitRequest::new(service, path), "never said") {
        Err(Error::Remote(body)) => body.code,
        other => panic!("{path}: {other:?}"),
    }
}

#[test]
fn a_repository_is_offered_by_its_whole_path_and_by_its_name() {
    let host = Host::new();
    host.repository("read/a.git");
    host.repository("write/b.git");
    let link = host.link();
    for path in [&host.at("read/a.git"), "a.git", "b.git", "./x/../b.git"] {
        let request = GitRequest::new(Service::UploadPack, path);
        offered(&link, &request, "refs/heads/main").expect(path);
    }
    let mut request = GitRequest::new(Service::UploadPack, "a.git");
    request.version = Some(2);
    let said = offered(&link, &request, "ls-refs").expect("it answers");
    assert!(said.contains("version 2"), "{said}");
    request.version = Some(3);
    let error = offered(&link, &request, "never said").expect_err("no such version");
    assert!(matches!(error, Error::Remote(body) if body.code == ErrorCode::BadRequest));
}

#[test]
fn a_push_to_what_is_not_there_makes_a_repository_and_a_fetch_does_not() {
    let host = Host::new();
    let link = host.link();
    let code = refused(&link, Service::UploadPack, "team/new.git");
    assert_eq!(code, ErrorCode::NotFound);
    assert!(!Path::new(&host.at("write/team")).exists());
    let request = GitRequest::new(Service::ReceivePack, "team/new.git");
    offered(&link, &request, "report-status").expect("it takes a push");
    let head = std::fs::read_to_string(host.at("write/team/new.git/HEAD")).expect("made");
    assert_eq!(head.trim(), "ref: refs/heads/main");
    // The second time it is there.
    offered(&link, &request, "report-status").expect("it takes a push");
}

#[test]
fn nothing_outside_the_folders_is_reached() {
    let host = Host::new();
    host.repository("other/c.git");
    host.repository("read/a.git");
    let link = host.link();
    for path in [
        &host.at("other/c.git"),
        &host.at("write/../other/c.git"),
        "../other/c.git",
    ] {
        for service in [Service::UploadPack, Service::ReceivePack] {
            let code = refused(&link, service, path);
            assert_eq!(code, ErrorCode::OutsideRoot, "{path}");
        }
    }
    let only_read = host.at("read/a.git");
    let code = refused(&link, Service::ReceivePack, &only_read);
    assert_eq!(code, ErrorCode::Denied);

    // A folder that is no repository, and one whose repository is beside its files.
    let work = host.at("write/work");
    git::ok(None, &["init", "--quiet", &work]);
    for service in [Service::UploadPack, Service::ReceivePack] {
        assert_eq!(refused(&link, service, "work"), ErrorCode::NotFound);
    }
}

/// Makes `link` lead to the folder `to`.
fn lead(link: &str, to: &str) {
    #[cfg(unix)]
    std::os::unix::fs::symlink(to, link).expect("a link");
    #[cfg(windows)]
    {
        let args = ["/c", "mklink", "/J", link, to].map(|arg| arg.replace('/', "\\"));
        let mut command = Command::new("cmd");
        command.args(["/c", "mklink", "/J"]).args(&args[3..]);
        assert!(command.output().expect("cmd runs").status.success());
    }
}

#[test]
fn a_link_that_leads_out_is_not_followed() {
    let host = Host::new();
    host.repository("other/c.git");
    lead(&host.at("write/out"), &host.at("other"));
    std::fs::create_dir(host.at("other/gone")).expect("made");
    lead(&host.at("write/nowhere"), &host.at("other/gone"));
    std::fs::remove_dir(host.at("other/gone")).expect("removed");
    let link = host.link();
    for path in ["out/c.git", "out/new.git", "nowhere", "nowhere/new.git"] {
        for service in [Service::UploadPack, Service::ReceivePack] {
            let code = refused(&link, service, path);
            assert_eq!(code, ErrorCode::OutsideRoot, "{path}");
        }
    }
    assert!(!Path::new(&host.at("other/gone")).exists());
    assert!(!Path::new(&host.at("other/new.git")).exists());
}

#[test]
fn a_grant_says_who_and_what_it_covers_is_looked_at_again() {
    let host = Host::new();
    host.repository("write/b.git");
    // `exec` is not `git`, and `git` without a folder is nothing.
    let without = [
        host.grant().with_permissions([Permission::Exec]),
        Grant::allowing([Permission::Git]),
    ];
    for grant in without {
        let link = Link::new(grant, ExecutionConfig::default());
        for service in [Service::UploadPack, Service::ReceivePack] {
            let code = refused(&link, service, "b.git");
            assert!(matches!(code, ErrorCode::Denied | ErrorCode::OutsideRoot));
        }
    }
    let covers = |grant: &Grant, service| {
        let request = GitRequest::new(service, host.at("write/b.git"));
        let metadata = request.to_metadata().expect("written");
        bohio::link::covers(grant, protocol::GIT, &metadata)
    };
    assert!(covers(&host.grant(), Service::ReceivePack));
    let narrowed = host.grant().with_git_write([host.at("other")]);
    assert!(!covers(&narrowed, Service::ReceivePack));
    let only_read = narrowed.with_git_read([host.at("write")]);
    assert!(covers(&only_read, Service::UploadPack));
    assert!(!covers(&only_read, Service::ReceivePack));
}
