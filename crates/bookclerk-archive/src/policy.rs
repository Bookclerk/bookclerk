//! What a walk keeps, by who made the archive.

/// Which entries one extraction keeps besides plain files.
///
/// Every policy admits names, refuses links and devices, and counts bytes
/// the same way; a policy only decides what content is expected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Policy {
    /// An archive a person uploaded: folder entries are skipped (files make
    /// their own), nested archives and operating systems' bookkeeping files
    /// ([`crate::EntryPath::is_system_file`]) are refused.
    #[default]
    Upload,
    /// A software package whose tree is checked against a digest: every
    /// folder, empty ones included, every file whatever it holds, and which
    /// files are executable ([`crate::Sink::set_executable`]) are kept.
    Package,
}
