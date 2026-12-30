// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Several shares as the top folders of one files source. Each share is a `bohio-smb` source of its own, which does
//! everything inside it; here a name is only led to its share, and the top, which holds no files, is listed.

use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use bohio_api::files::{failure, word};
use bohio_api::guatiao::library::{Object, ProviderError};
use bohio_api::model::{DirEntryModel, FileStat, OpenModel, SourceInfo, TimeModel, VfsStat};
use bohio_api::{DirReader, Directory, File, FilesSource, vocab};
use bohio_smb::Smb;

struct Share {
    name: String,
    source: Smb,
    /// The share's top, once it was opened: a handle is its path, so it holds nothing on the server.
    top: OnceLock<Object<dyn Directory>>,
}

impl Share {
    fn top(&self) -> Result<&Object<dyn Directory>, ProviderError> {
        if let Some(top) = self.top.get() {
            return Ok(top);
        }
        let top = self.source.open_dir("/")?;
        Ok(self.top.get_or_init(|| top))
    }
}

/// Where a name is.
enum At<'a> {
    /// The list of shares.
    Top,
    /// The share, and the path inside it: `.` for its own top.
    In(&'a Share, String),
}

#[derive(Clone)]
pub(crate) struct Shares(Arc<Vec<Share>>);

fn denied(what: &str) -> ProviderError {
    failure(word::DENIED, what)
}

const FIXED: &str =
    "the shares are what the source was set to serve: none is made, removed or renamed";

fn directory_stat() -> FileStat {
    FileStat {
        kind: vocab::file_kind::DIR.to_owned(),
        ..FileStat::default()
    }
}

impl Shares {
    pub(crate) fn new(shares: Vec<(String, Smb)>) -> Self {
        Self(Arc::new(
            shares
                .into_iter()
                .map(|(name, source)| Share {
                    name,
                    source,
                    top: OnceLock::new(),
                })
                .collect(),
        ))
    }

    /// The share and path of `relative`, a `/`-separated name below the top.
    fn at(&self, relative: &str) -> Result<At<'_>, ProviderError> {
        if relative.starts_with('/')
            || relative.contains('\0')
            || relative.split('/').any(|part| part == "..")
        {
            return Err(failure(
                word::OUTSIDE,
                "a name below a directory has no `..` and is not absolute",
            ));
        }
        let mut parts = relative
            .split('/')
            .filter(|part| !part.is_empty() && *part != ".");
        let Some(name) = parts.next() else {
            return Ok(At::Top);
        };
        let share = self
            .0
            .iter()
            .find(|share| share.name.eq_ignore_ascii_case(name))
            .ok_or_else(|| failure(word::NOT_FOUND, &format!("no share `{name}` is served")))?;
        let rest = parts.collect::<Vec<_>>().join("/");
        Ok(At::In(
            share,
            if rest.is_empty() {
                ".".to_owned()
            } else {
                rest
            },
        ))
    }

    /// The share and path of a name that something is to be done to as itself: neither the top nor a share.
    fn within(&self, relative: &str) -> Result<(&Share, String), ProviderError> {
        match self.at(relative)? {
            At::In(share, rest) if rest != "." => Ok((share, rest)),
            _ => Err(denied(FIXED)),
        }
    }

    /// Both names, which must be in one share to be renamed or linked in one step.
    fn pair(&self, from: &str, to: &str) -> Result<(&Share, String, String), ProviderError> {
        let (share, from) = self.within(from)?;
        let (other, to) = self.within(to)?;
        if !std::ptr::eq(share, other) {
            return Err(failure(
                word::CROSSES_DEVICES,
                "the two names are on different shares",
            ));
        }
        Ok((share, from, to))
    }
}

/// A path of the source as a name below its top.
fn below_top(path: &str) -> Result<&str, ProviderError> {
    path.strip_prefix('/')
        .map(|rest| rest.trim_start_matches('/'))
        .ok_or_else(|| {
            failure(
                word::INVALID,
                "a directory of an smb source starts with `/`",
            )
        })
}

impl FilesSource for Shares {
    fn describe(&self) -> Result<SourceInfo, ProviderError> {
        let mut away = Vec::new();
        let mut info = None;
        for share in self.0.iter() {
            let found = share.source.describe()?;
            if let Some(reason) = &found.reason {
                away.push(reason.clone());
            }
            if found.available || info.is_none() {
                info = Some(found);
            }
        }
        let info = info.ok_or_else(|| failure(word::NOT_FOUND, "no share is served"))?;
        // One share that answers is enough; what another one lacks is told when it is opened.
        if info.available {
            return Ok(info);
        }
        away.dedup();
        Ok(info.unavailable(&away.join("; ")))
    }

    fn open_dir(&self, path: &str) -> Result<Object<dyn Directory>, ProviderError> {
        Directory::open_dir(&Top(self.clone()), below_top(path)?)
    }

    fn rename_across(
        &self,
        from_root: &str,
        from: &str,
        to_root: &str,
        to: &str,
        overwrite: bool,
    ) -> Result<(), ProviderError> {
        let whole = |root: &str, name: &str| -> Result<String, ProviderError> {
            Ok(format!("{}/{name}", below_top(root)?))
        };
        let (from, to) = (whole(from_root, from)?, whole(to_root, to)?);
        let (share, from, to) =
            self.pair(from.trim_start_matches('/'), to.trim_start_matches('/'))?;
        share.top()?.rename(&from, &to, overwrite)
    }
}

/// The directory that holds the shares.
struct Top(Shares);

/// Runs `$do` in the share `$relative` is in, or answers `$top` for the top itself.
macro_rules! led {
    ($self:ident, $relative:ident, $top:expr, |$inside:ident, $path:ident| $do:expr) => {
        match $self.0.at($relative)? {
            At::Top => $top,
            At::In(share, $path) => {
                let $inside = share.top()?;
                $do
            }
        }
    };
}

impl Directory for Top {
    fn open_dir(&self, relative: &str) -> Result<Object<dyn Directory>, ProviderError> {
        led!(
            self,
            relative,
            Ok(Top(self.0.clone()).into_object()),
            |inside, path| inside.open_dir(&path)
        )
    }

    fn stat(&self, relative: &str, follow: bool) -> Result<FileStat, ProviderError> {
        led!(self, relative, Ok(directory_stat()), |inside, path| inside
            .stat(&path, follow))
    }

    fn read_dir(&self, relative: &str) -> Result<Object<dyn DirReader>, ProviderError> {
        led!(
            self,
            relative,
            Ok(Listed(Mutex::new(
                self.0
                    .0
                    .iter()
                    .map(|share| DirEntryModel {
                        name: share.name.clone(),
                        stat: Some(directory_stat()),
                        unnamed: false,
                    })
                    .collect(),
            ))
            .into_object()),
            |inside, path| inside.read_dir(&path)
        )
    }

    fn open_file(
        &self,
        relative: &str,
        options: OpenModel,
    ) -> Result<Object<dyn File>, ProviderError> {
        led!(
            self,
            relative,
            Err(failure(word::IS_A_DIRECTORY, "a directory")),
            |inside, path| inside.open_file(&path, options)
        )
    }

    fn create_dir(
        &self,
        relative: &str,
        mode: Option<u32>,
        parents: bool,
    ) -> Result<(), ProviderError> {
        let there = || {
            if parents {
                Ok(())
            } else {
                Err(failure(word::EXISTS, "the name exists"))
            }
        };
        match self.0.at(relative) {
            Ok(At::Top) => there(),
            Ok(At::In(_, path)) if path == "." => there(),
            Ok(At::In(share, path)) => share.top()?.create_dir(&path, mode, parents),
            // A name at the top that no share has would be a new share.
            Err(error) if !relative.trim_end_matches('/').contains('/') => Err(
                if bohio_api::files::failure_kind(&error) == Some(word::NOT_FOUND) {
                    denied(FIXED)
                } else {
                    error
                },
            ),
            Err(error) => Err(error),
        }
    }

    fn remove_dir(&self, relative: &str) -> Result<(), ProviderError> {
        let (share, path) = self.0.within(relative)?;
        share.top()?.remove_dir(&path)
    }

    fn remove_dir_all(&self, relative: &str) -> Result<(), ProviderError> {
        let (share, path) = self.0.within(relative)?;
        share.top()?.remove_dir_all(&path)
    }

    fn remove_file(&self, relative: &str) -> Result<(), ProviderError> {
        let (share, path) = self.0.within(relative)?;
        share.top()?.remove_file(&path)
    }

    fn rename(&self, from: &str, to: &str, overwrite: bool) -> Result<(), ProviderError> {
        let (share, from, to) = self.0.pair(from, to)?;
        share.top()?.rename(&from, &to, overwrite)
    }

    fn hard_link(&self, from: &str, to: &str) -> Result<(), ProviderError> {
        let (share, from, to) = self.0.pair(from, to)?;
        share.top()?.hard_link(&from, &to)
    }

    fn symlink(&self, target: &str, link: &str, to_directory: bool) -> Result<(), ProviderError> {
        let (share, path) = self.0.within(link)?;
        share.top()?.symlink(target, &path, to_directory)
    }

    fn read_link(&self, relative: &str) -> Result<String, ProviderError> {
        let (share, path) = self.0.within(relative)?;
        share.top()?.read_link(&path)
    }

    fn set_times(
        &self,
        relative: &str,
        accessed: Option<TimeModel>,
        modified: Option<TimeModel>,
    ) -> Result<(), ProviderError> {
        led!(self, relative, Err(denied(FIXED)), |inside, path| inside
            .set_times(&path, accessed, modified))
    }

    fn set_mode(&self, relative: &str, mode: u32) -> Result<(), ProviderError> {
        led!(self, relative, Err(denied(FIXED)), |inside, path| inside
            .set_mode(&path, mode))
    }

    fn set_readonly(&self, relative: &str, readonly: bool) -> Result<(), ProviderError> {
        led!(self, relative, Err(denied(FIXED)), |inside, path| inside
            .set_readonly(&path, readonly))
    }

    fn statvfs(&self, relative: &str) -> Result<VfsStat, ProviderError> {
        led!(
            self,
            relative,
            Err(ProviderError::unsupported(
                "the list of shares is on no file system"
            )),
            |inside, path| inside.statvfs(&path)
        )
    }
}

/// The listing of the top.
struct Listed(Mutex<Vec<DirEntryModel>>);

impl DirReader for Listed {
    fn next(&self, max: u64) -> Result<Vec<DirEntryModel>, ProviderError> {
        let mut left = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let count = left.len().min(usize::try_from(max).unwrap_or(usize::MAX));
        Ok(left.drain(..count).collect())
    }
}

#[cfg(test)]
mod tests {
    use bohio_api::FilesSource;
    use bohio_api::files::{failure_kind, word};
    use bohio_api::guatiao::Secret;
    use bohio_api::guatiao::library::ProviderError;
    use bohio_smb::{Smb, SmbSettings};

    use super::Shares;

    /// Shares of a machine that does not exist: only what needs no server is asked of them.
    fn shares() -> Shares {
        Shares::new(
            ["data", "media"]
                .map(|name| {
                    let mut settings = SmbSettings::new("host.invalid", name, "ada");
                    settings.password = Some(Secret::new("x".to_owned()));
                    (name.to_owned(), Smb::try_from(settings).unwrap())
                })
                .into(),
        )
    }

    fn kind(result: Result<(), ProviderError>) -> Option<&'static str> {
        failure_kind(&result.unwrap_err())
    }

    #[test]
    fn the_top_lists_the_shares_and_is_left_as_it_is() {
        let top = shares().open_dir("/").unwrap();
        assert_eq!(top.stat(".", true).unwrap().kind, "dir");
        let reader = top.read_dir(".").unwrap();
        let mut names = Vec::new();
        loop {
            let batch = reader.next(1).unwrap();
            if batch.is_empty() {
                break;
            }
            names.extend(batch.into_iter().map(|entry| entry.name));
        }
        assert_eq!(names, ["data", "media"]);
        assert_eq!(kind(top.remove_dir_all(".")), Some(word::DENIED));
        assert_eq!(kind(top.remove_dir_all("data")), Some(word::DENIED));
        assert_eq!(kind(top.rename("data", "other", false)), Some(word::DENIED));
        assert_eq!(
            kind(top.create_dir("other", None, false)),
            Some(word::DENIED)
        );
        assert_eq!(
            kind(top.create_dir("Media", None, false)),
            Some(word::EXISTS)
        );
        assert!(top.create_dir("Media", None, true).is_ok());
    }

    #[test]
    fn a_name_leads_to_its_share_and_no_further() {
        let shares = shares();
        let top = shares.open_dir("/").unwrap();
        assert_eq!(kind(top.remove_file("nothing/a")), Some(word::NOT_FOUND));
        assert_eq!(
            kind(top.remove_file("data/../media/a")),
            Some(word::OUTSIDE)
        );
        assert_eq!(kind(top.remove_file("/data/a")), Some(word::OUTSIDE));
        assert_eq!(
            kind(top.rename("data/a", "media/a", false)),
            Some(word::CROSSES_DEVICES)
        );
        assert_eq!(
            kind(shares.rename_across("/data", "a", "/media", "a", false)),
            Some(word::CROSSES_DEVICES)
        );
        assert_eq!(
            shares.open_dir("data").err().map(|_| ()),
            Some(()),
            "a directory of the source starts with `/`"
        );
    }
}
