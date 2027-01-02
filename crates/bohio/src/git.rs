//! A git repository of this host, for a peer that holds `git`: serves one `bohio-git/1` stream.
//!
//! The peer says which of git's two services it wants and on which repository, and nothing else: no argument, variable or
//! working directory of the peer reaches the git that is started. The repository must lie, links followed, under a folder of
//! the peer's `[peer.<id>.git]`.

#![forbid(unsafe_code)]

use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use bohio_api::model::ExecStart;
use bohio_proto::exec::{Exit, Output, Request, Stdin};
use bohio_proto::git::{GitRequest, MAX_VERSION, Service};
use bohio_proto::{ErrorBody, ErrorCode};
use coqui_transport::Channel;

use crate::access::NATIVE_ID;
use crate::exec;
use crate::fs::path::{Syntax, locate_in, outside_root};
use crate::policy::{Grant, Permission};

/// The program, looked for on the host's own `PATH`.
const GIT: &str = "git";

/// How git is told which version of its protocol the other side speaks.
const VERSION: &str = "GIT_PROTOCOL";

/// How long making an empty repository may take.
const MAKING: Duration = Duration::from_secs(60);

/// Serves one `bohio-git/1` stream whose open carried `metadata`, until git has ended and its last frame is sent. A push to a
/// repository that is not there makes it first, bare. `context` is that of an exec, with the peer's grant.
///
/// # Errors
///
/// The [`ErrorBody`] sent to the peer: `bad_request` for a request that cannot be read, `denied` for a peer without `git` or a
/// push where it may only read, `outside_root` for a path outside its folders, `not_found` for what is no repository or a host
/// without git, and what [`exec::serve`] answers.
pub fn serve(
    channel: Arc<dyn Channel>,
    metadata: &[u8],
    context: &exec::Context<'_>,
) -> Result<Exit, ErrorBody> {
    // Git is the one program, run by the host itself: an exec source may be another machine, where the folders are not.
    let grant = Grant::allowing([Permission::Exec])
        .with_programs([GIT])
        .with_env([VERSION])
        .with_sources([NATIVE_ID]);
    let run = exec::Context {
        grant: &grant,
        ..*context
    };
    let started = request(metadata, context.grant, &run).and_then(|request| {
        request
            .to_metadata()
            .map_err(|_| ErrorBody::new(ErrorCode::Internal, "the command could not be written"))
    });
    match started {
        Ok(request) => exec::serve(channel, &request, &run),
        Err(error) => {
            if let Ok(frame) = Output::Error(error.clone()).encode() {
                let _ = crate::stream::send_until(
                    channel.as_ref(),
                    &frame,
                    context.config.poll_interval.0,
                    &|| channel.is_closed(),
                );
            }
            Err(error)
        }
    }
}

/// Whether `grant` still covers what a `bohio-git/1` stream opened with. A request that cannot be read is covered, so
/// [`serve`] answers it.
pub(crate) fn covers(grant: &Grant, metadata: &[u8]) -> bool {
    GitRequest::from_metadata(metadata).map_or(true, |request| folders(grant, &request).is_ok())
}

/// The command for what the peer asked, on a repository that is there.
fn request(metadata: &[u8], grant: &Grant, run: &exec::Context<'_>) -> Result<Request, ErrorBody> {
    let asked = GitRequest::from_metadata(metadata)
        .map_err(|_| ErrorBody::new(ErrorCode::BadRequest, "the request cannot be read"))?;
    if asked.version.is_some_and(|version| version > MAX_VERSION) {
        return Err(ErrorBody::new(
            ErrorCode::BadRequest,
            "git has no such version of its protocol",
        ));
    }
    if !run.config.enabled {
        return Err(ErrorBody::new(
            ErrorCode::Unsupported,
            "this host does not run processes",
        ));
    }
    let repository = repository(&folders(grant, &asked)?, asked.service, run)?;
    let repository = repository.to_str().ok_or_else(|| {
        ErrorBody::new(
            ErrorCode::BadRequest,
            "the repository's path is not Unicode text",
        )
    })?;
    let argv: &[&str] = match asked.service {
        // Not `path/.git` or `path.git` when `path` is meant.
        Service::UploadPack => &[GIT, "upload-pack", "--strict", repository],
        // What tidies up after a push ends with it: a process left behind would be ended in the middle.
        _ => &[
            GIT,
            "-c",
            "gc.autoDetach=false",
            "-c",
            "maintenance.autoDetach=false",
            "receive-pack",
            repository,
        ],
    };
    let mut request = Request::argv(argv.iter().copied());
    request.stdin = Stdin::Open;
    if let Some(version) = asked.version {
        let set = &mut request.env.set;
        set.insert(VERSION.to_owned(), format!("version={version}"));
    }
    Ok(request)
}

/// Where the repository may be: folders of the grant, each with the path below it.
fn folders<'a>(
    grant: &'a Grant,
    asked: &GitRequest,
) -> Result<Vec<(&'a Path, PathBuf)>, ErrorBody> {
    let denied = |why| ErrorBody::new(ErrorCode::Denied, why);
    if !grant.allows(Permission::Git) {
        return Err(denied("this peer may not use git repositories"));
    }
    let (write, read) = (grant.git_write(), grant.git_read());
    let all = [write, read].concat();
    let reads = asked.service == Service::UploadPack;
    let within = if reads { all.as_slice() } else { write };
    let found = locate_in(within, &asked.path, Syntax::Host).map_err(|error| {
        let only_read = !reads && locate_in(&all, &asked.path, Syntax::Host).is_ok();
        if only_read {
            denied("this peer may only fetch from that repository")
        } else {
            error
        }
    })?;
    let folders = write.iter().chain(if reads { read } else { &[] });
    let folders = folders.map(PathBuf::as_path);
    // A path that does not say where it begins is looked for in each folder.
    let folders: Vec<_> = if Path::new(&asked.path).has_root() {
        folders.skip(found.root).take(1).collect()
    } else {
        folders.collect()
    };
    if folders.is_empty() {
        return Err(denied("this peer's grant names no folder for that"));
    }
    Ok(folders
        .into_iter()
        .map(|folder| (folder, found.relative.clone()))
        .collect())
}

/// The repository in the first of `folders` that has it, made in the first of them for a push when none does.
fn repository(
    folders: &[(&Path, PathBuf)],
    service: Service,
    run: &exec::Context<'_>,
) -> Result<PathBuf, ErrorBody> {
    let mut missing = None;
    for (folder, below) in folders {
        match place(folder, below)? {
            Place::There(path) if is_repository(&path) => return Ok(path),
            Place::Free(path) => {
                missing.get_or_insert(path);
            }
            Place::There(_) | Place::NoFolder => {}
        }
    }
    match missing {
        Some(path) if service == Service::ReceivePack => {
            make(&path, run)?;
            Ok(path)
        }
        _ => Err(ErrorBody::new(
            ErrorCode::NotFound,
            "there is no git repository at that path",
        )),
    }
}

/// What is at a path below a folder, links followed.
enum Place {
    There(PathBuf),
    /// Nothing, and it can be made here.
    Free(PathBuf),
    /// Not even the folder.
    NoFolder,
}

fn place(folder: &Path, below: &Path) -> Result<Place, ErrorBody> {
    let failed = |_| ErrorBody::new(ErrorCode::Io, "the path cannot be read on the host");
    let folder = match folder.canonicalize() {
        Ok(folder) => folder,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Place::NoFolder),
        Err(error) => return Err(failed(error)),
    };
    let mut real = folder.clone();
    let mut names = below.iter();
    while let Some(name) = names.next() {
        let next = real.join(name);
        match next.symlink_metadata() {
            Err(error) if error.kind() == ErrorKind::NotFound => {
                return Ok(Place::Free(plain(&next.join(names.as_path()))));
            }
            Err(error) => return Err(failed(error)),
            // A link that leads nowhere is refused with the others: making what it names would follow it.
            Ok(_) => real = next.canonicalize().map_err(|_| outside_root())?,
        }
        if !real.starts_with(&folder) {
            return Err(outside_root());
        }
    }
    Ok(Place::There(plain(&real)))
}

/// `path` without the `\\?\` that Windows puts before a real path, which git does not read.
fn plain(path: &Path) -> PathBuf {
    let Some(text) = path.to_str().filter(|_| cfg!(windows)) else {
        return path.to_owned();
    };
    match text.strip_prefix(r"\\?\UNC\") {
        Some(share) => PathBuf::from(format!(r"\\{share}")),
        None => PathBuf::from(text.strip_prefix(r"\\?\").unwrap_or(text)),
    }
}

/// Whether `path` itself holds a repository, as git tells: not a work tree with one in its `.git`, which may lead elsewhere.
fn is_repository(path: &Path) -> bool {
    path.join("HEAD").is_file() && path.join("objects").is_dir() && path.join("refs").is_dir()
}

/// Makes an empty bare repository at `path`, and the folders before it.
fn make(path: &Path, run: &exec::Context<'_>) -> Result<(), ErrorBody> {
    let failed = |why: &str| {
        ErrorBody::new(
            ErrorCode::Io,
            format!("the repository could not be made: {why}"),
        )
    };
    let path = path.to_str().ok_or_else(|| failed("its path is no text"))?;
    let argv = [
        GIT,
        "init",
        "--quiet",
        "--bare",
        "--initial-branch=main",
        path,
    ];
    let source = run.sources.exec_for(run.grant, None)?;
    let start = ExecStart {
        argv: argv.map(str::to_owned).to_vec(),
        path: Some(run.path.to_string_lossy().into_owned()),
        listed: true,
        ..ExecStart::default()
    };
    let process = source
        .get()
        .start(start)
        .map_err(|error| failed(error.message()))?;
    let end = Instant::now() + MAKING;
    let exit = loop {
        if let Some(exit) = process.wait(100).map_err(|error| failed(error.message()))? {
            break exit;
        }
        if Instant::now() > end {
            let _ = process.kill();
            return Err(failed("git did not end"));
        }
    };
    tracing::info!(code = ?exit.code, "made a git repository for a peer");
    if exit.code == Some(0) {
        Ok(())
    } else {
        Err(failed("git refused"))
    }
}
