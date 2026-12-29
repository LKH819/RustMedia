//! What only the operating system can tell or do. Each system has its own file with the same functions.

#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use self::windows::*;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use self::macos::*;

/// How far a look for a newer version is that the person asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum UpdateNews {
    Checking,
    /// There is no newer one.
    Newest,
    /// This version is on its way.
    Downloading(String),
    /// This version is here, and is put in place after closing.
    Ready(String),
    /// What did not work, and why.
    Failed(String),
}

impl UpdateNews {
    /// Whether more will follow.
    pub fn is_busy(&self) -> bool {
        matches!(self, UpdateNews::Checking | UpdateNews::Downloading(_))
    }
}
