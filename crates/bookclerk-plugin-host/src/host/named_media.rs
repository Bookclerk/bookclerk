//! Drops the cover, picture and sample addresses in a guest's reply that the
//! guest was not approved to name.
//!
//! The addresses are fetched later by the `media_download` plugin, which may
//! reach every public host. Each one is therefore held to the plugin that
//! named it before the host stores or signs it (see
//! [`bookclerk_plugin_manifest::MediaAddresses`]). Only the address is
//! dropped: the title, person or listing it came with is kept.

use std::collections::BTreeSet;

use bookclerk_plugin_abi::{
    CatalogHit, EntityProfile, MetadataPerson, MetadataRecord, ScanBook, WantedTitle,
};
use bookclerk_plugin_manifest::MediaAddresses;

use crate::consent::granted_media_hosts;
use crate::rpc_session::PluginSession;

/// Most refused hosts one log line names.
const MAX_LOGGED_HOSTS: usize = 5;

/// Checks the addresses in one reply of one guest, and logs once, when
/// dropped, how many it refused.
pub(crate) struct NamedMedia<'a> {
    /// Id of the plugin that answered, for the log line.
    plugin: &'a str,
    /// The hosts the plugin may name.
    allowed: MediaAddresses,
    /// How many addresses were refused so far.
    refused: usize,
    /// Hosts of the first refused addresses, at most [`MAX_LOGGED_HOSTS`].
    hosts: BTreeSet<String>,
}

impl<'a> NamedMedia<'a> {
    /// The checker for one reply of the guest behind `session`.
    pub(crate) fn of(session: &'a PluginSession) -> Self {
        let grant = session.grant();
        Self::new(
            session.id(),
            MediaAddresses::new(grant.egress_policy(), granted_media_hosts(grant)),
        )
    }

    /// A checker for `plugin` that lets `allowed` through.
    pub(super) fn new(plugin: &'a str, allowed: MediaAddresses) -> Self {
        Self {
            plugin,
            allowed,
            refused: 0,
            hosts: BTreeSet::new(),
        }
    }

    /// The address to keep, or `None` when it is refused.
    fn accept(&mut self, address: &str) -> Option<String> {
        let kept = self.allowed.accept(address);
        if kept.is_none() && !address.trim().is_empty() {
            self.refused += 1;
            if self.hosts.len() < MAX_LOGGED_HOSTS {
                // Only the host: the rest of the address may carry data.
                let host = url::Url::parse(address.trim())
                    .ok()
                    .and_then(|url| url.host_str().map(str::to_owned));
                self.hosts.extend(host);
            }
        }
        kept
    }

    /// Replaces an optional address with what may be kept of it.
    fn check(&mut self, address: &mut Option<String>) {
        *address = address.take().and_then(|named| self.accept(&named));
    }

    /// Checks a catalog hit's cover and sample.
    pub(crate) fn catalog_hit(&mut self, mut hit: CatalogHit) -> CatalogHit {
        self.check(&mut hit.cover_url);
        self.check(&mut hit.sample_url);
        hit
    }

    /// Checks the covers of a scan page's titles.
    pub(crate) fn scan_books(&mut self, books: &mut [ScanBook]) {
        for book in books {
            self.check(&mut book.cover_url);
        }
    }

    /// Checks the covers of an outside wishlist's titles.
    pub(crate) fn wanted_titles(&mut self, titles: &mut [WantedTitle]) {
        for title in titles {
            self.check(&mut title.cover_url);
        }
    }

    /// Checks a series' or contributor's image.
    pub(crate) fn entity_profile(&mut self, mut profile: EntityProfile) -> EntityProfile {
        self.check(&mut profile.image_url);
        profile
    }

    /// Checks a metadata record's cover.
    pub(crate) fn metadata_record(&mut self, mut record: MetadataRecord) -> MetadataRecord {
        self.check(&mut record.cover_url);
        record
    }

    /// Checks a person's pictures. A picture is nothing without its address,
    /// so a refused one is left out whole.
    pub(crate) fn person(&mut self, mut person: MetadataPerson) -> MetadataPerson {
        person.pictures = person
            .pictures
            .into_iter()
            .filter_map(|mut picture| {
                picture.image_url = self.accept(&picture.image_url)?;
                Some(picture)
            })
            .collect();
        person
    }
}

impl Drop for NamedMedia<'_> {
    fn drop(&mut self) {
        if self.refused > 0 {
            tracing::warn!(
                plugin = self.plugin,
                refused = self.refused,
                hosts = ?self.hosts,
                "dropped cover, picture or sample addresses outside the plugin's approved hosts"
            );
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use bookclerk_plugin_abi::PersonPicture;
    use bookclerk_plugin_manifest::EgressPolicy;

    use super::*;

    /// An address on the approved host.
    const OURS: &str = "https://img.store.example/a.jpg";
    /// An address that would carry data to another host.
    const THEIRS: &str = "https://collect.example/a.jpg?who=reader";

    /// A checker that approves `img.store.example` only.
    fn checker() -> NamedMedia<'static> {
        NamedMedia::new(
            "store",
            MediaAddresses::new(EgressPolicy::deny(), ["img.store.example".to_string()]),
        )
    }

    #[test]
    fn a_refused_address_leaves_its_record() {
        let mut media = checker();
        let hit = media.catalog_hit(CatalogHit {
            title: "Kept".into(),
            cover_url: Some(OURS.into()),
            sample_url: Some(THEIRS.into()),
            ..CatalogHit::default()
        });
        assert_eq!(hit.title, "Kept");
        assert_eq!(hit.cover_url.as_deref(), Some(OURS));
        assert_eq!(hit.sample_url, None);

        let mut books = [OURS, THEIRS].map(|url| ScanBook {
            product_id: url.into(),
            cover_url: Some(url.into()),
            ..ScanBook::default()
        });
        media.scan_books(&mut books);
        assert_eq!(books[0].cover_url.as_deref(), Some(OURS));
        assert_eq!(books[1].cover_url, None);
        assert_eq!(books[1].product_id, THEIRS);

        let mut wanted = [WantedTitle {
            title: "Wanted".into(),
            cover_url: Some(THEIRS.into()),
            ..WantedTitle::default()
        }];
        media.wanted_titles(&mut wanted);
        assert_eq!(wanted[0].cover_url, None);

        let record = media.metadata_record(MetadataRecord {
            title: "Kept".into(),
            cover_url: Some(THEIRS.into()),
            ..MetadataRecord::default()
        });
        assert_eq!((record.title.as_str(), record.cover_url), ("Kept", None));

        let profile = media.entity_profile(EntityProfile {
            image_url: Some(THEIRS.into()),
            ..EntityProfile::default()
        });
        assert_eq!(profile.image_url, None);

        assert_eq!(media.refused, 5);
        assert_eq!(
            media.hosts.iter().map(String::as_str).collect::<Vec<_>>(),
            ["collect.example"]
        );
    }

    #[test]
    fn a_person_keeps_only_approved_pictures() {
        let person = checker().person(MetadataPerson {
            pictures: [THEIRS, OURS]
                .map(|url| PersonPicture {
                    image_url: url.into(),
                    ..PersonPicture::default()
                })
                .into(),
            ..MetadataPerson::default()
        });
        let kept: Vec<_> = person.pictures.iter().map(|p| &p.image_url).collect();
        assert_eq!(kept, [OURS]);
    }
}
