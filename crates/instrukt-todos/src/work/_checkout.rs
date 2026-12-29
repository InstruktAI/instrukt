//! What a command reads of its caller's checkout: where it is, its branch,
//! its head, and whether work in it is settled. For a caller on this
//! computer git answers; a caller elsewhere sends what git told it there,
//! and nothing of that path is looked at here.

use std::path::{Path, PathBuf};

use instrukt_core::git;
use instrukt_core::ids::CommitSha;
use serde::{Deserialize, Serialize};

use super::_attempts;
use super::_error::WorkError;

/// A checkout as its own computer sees it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Checkout {
    pub root: PathBuf,
    /// Empty when the head is detached.
    pub branch: String,
    pub head: CommitSha,
    /// Why work in it is not settled, if it is not.
    pub unsettled: Option<String>,
}

impl Checkout {
    /// The checkout `dir` lies in; `None` outside one.
    pub fn containing(dir: &Path) -> Result<Option<Self>, WorkError> {
        let here = Checkouts::Here;
        let Some(root) = here.containing(dir)? else {
            return Ok(None);
        };
        let unsettled = match here.settled(&root) {
            Ok(()) => None,
            Err(WorkError::Refused(reason)) => Some(reason),
            Err(error) => return Err(error),
        };
        Ok(Some(Self {
            branch: here.branch(&root)?,
            head: here.head(&root)?,
            root,
            unsettled,
        }))
    }
}

/// Where a command's checkout facts come from.
#[derive(Clone, Copy)]
pub(crate) enum Checkouts<'a> {
    /// Git on this computer.
    Here,
    /// The one checkout a caller elsewhere sent, if it sent one.
    Sent(Option<&'a Checkout>),
}

impl<'a> Checkouts<'a> {
    fn sent(checkout: Option<&'a Checkout>, path: &Path) -> Result<&'a Checkout, WorkError> {
        checkout
            .filter(|checkout| checkout.root == path)
            .ok_or_else(|| {
                WorkError::refused("the command did not come from the todo's recorded checkout")
            })
    }

    /// `path` resolved, to compare with a recorded checkout.
    pub fn root(self, path: &Path) -> Result<PathBuf, WorkError> {
        match self {
            Self::Here => _attempts::canonical(path),
            Self::Sent(checkout) => Ok(Self::sent(checkout, path)?.root.clone()),
        }
    }

    /// Whether `recorded` still is a checkout and is the one at `path`.
    pub fn same(self, recorded: &Path, path: &Path) -> Result<bool, WorkError> {
        match self {
            Self::Here => {
                Ok(recorded.is_dir()
                    && _attempts::canonical(recorded)? == _attempts::canonical(path)?)
            }
            Self::Sent(_) => Ok(recorded == path),
        }
    }

    /// The root of the checkout `dir` lies in.
    pub fn containing(self, dir: &Path) -> Result<Option<PathBuf>, WorkError> {
        match self {
            Self::Here => git::worktree_root(dir)?
                .map(|root| _attempts::canonical(&root))
                .transpose(),
            Self::Sent(checkout) => Ok(checkout.map(|checkout| checkout.root.clone())),
        }
    }

    pub fn branch(self, path: &Path) -> Result<String, WorkError> {
        match self {
            Self::Here => Ok(git::run(path, ["branch", "--show-current"])?),
            Self::Sent(checkout) => Ok(Self::sent(checkout, path)?.branch.clone()),
        }
    }

    pub fn head(self, path: &Path) -> Result<CommitSha, WorkError> {
        match self {
            Self::Here => _attempts::head(path, "HEAD"),
            Self::Sent(checkout) => Ok(Self::sent(checkout, path)?.head.clone()),
        }
    }

    /// Refuses a checkout with uncommitted changes or an unfinished git
    /// operation.
    pub fn settled(self, path: &Path) -> Result<(), WorkError> {
        match self {
            Self::Here => _attempts::clean(path),
            Self::Sent(checkout) => match &Self::sent(checkout, path)?.unsettled {
                None => Ok(()),
                Some(reason) => Err(WorkError::refused(reason.clone())),
            },
        }
    }
}
