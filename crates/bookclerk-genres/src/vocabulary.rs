//! The curated vocabulary: concepts, their facets and tree, and the lookup
//! tables the matcher reads, parsed and validated from the bundled data.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::OnceLock;

use serde::Deserialize;

use crate::normalize::label_key;

/// The vocabulary file compiled into the crate.
const VOCABULARY_TOML: &str = include_str!("../vocab/vocabulary.toml");
/// Thema codes, parents and English headings compiled into the crate.
const THEMA_TSV: &str = include_str!("../vocab/thema-en.tsv");
/// EDItEUR's BISAC-to-Thema code pairs compiled into the crate.
const BISAC_THEMA_TSV: &str = include_str!("../vocab/bisac-thema.tsv");

/// The vocabulary file format this crate reads.
const SUPPORTED_VERSION: u32 = 1;
/// The deepest a concept may sit below its facet's roots, counting the root
/// as level 1, so a tree never asks a patron to open more than two levels.
const MAX_DEPTH: usize = 3;

/// A concept's stable identifier, such as `epic-fantasy`.
///
/// Ids are lower-case ASCII letters, digits and single hyphens, never start
/// or end with a hyphen, and never change once released: stored genre
/// assignments, patron scopes and admin overrides refer to them.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConceptId(String);

/// The error returned when text is not a valid [`ConceptId`].
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
#[error("invalid genre concept id {0:?}: use lower-case letters, digits and single hyphens")]
pub struct InvalidConceptId(pub String);

impl ConceptId {
    /// Parses a concept id.
    ///
    /// # Arguments
    ///
    /// * `text` - The id as stored or written in the vocabulary file.
    ///
    /// # Returns
    ///
    /// The validated id.
    ///
    /// # Errors
    ///
    /// [`InvalidConceptId`] when the text is empty, longer than 64 bytes, or
    /// holds anything but lower-case ASCII letters, digits and single inner
    /// hyphens.
    pub fn parse(text: &str) -> Result<Self, InvalidConceptId> {
        let shaped = !text.is_empty()
            && text.len() <= 64
            && !text.starts_with('-')
            && !text.ends_with('-')
            && !text.contains("--")
            && text
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
        if shaped {
            Ok(Self(text.to_owned()))
        } else {
            Err(InvalidConceptId(text.to_owned()))
        }
    }

    /// Returns the id's text.
    ///
    /// # Returns
    ///
    /// The id as stored.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for ConceptId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// One of the vocabulary's four independent dimensions. A book carries
/// concepts from any number of facets at once.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Facet {
    /// What kind of story or subject the book is: the browsable tree
    /// (Fantasy > Epic fantasy, History > Military history).
    Genre,
    /// Who the book is written for: children, teens or adults.
    Audience,
    /// How the book is made: short stories, dramatized, graphic novel.
    Form,
    /// What the book is about or does inside its genre: tropes, settings,
    /// representation (found family, enemies to lovers, LGBTQ+).
    Theme,
}

impl Facet {
    /// Returns the facet's stored name.
    ///
    /// # Returns
    ///
    /// `genre`, `audience`, `form` or `theme`, as the vocabulary file and
    /// the database spell it.
    pub fn as_str(self) -> &'static str {
        match self {
            Facet::Genre => "genre",
            Facet::Audience => "audience",
            Facet::Form => "form",
            Facet::Theme => "theme",
        }
    }
}

/// One concept of the vocabulary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Concept {
    /// The concept's stable id.
    pub id: ConceptId,
    /// The facet the concept belongs to.
    pub facet: Facet,
    /// The concept one level up in the same facet, or `None` for a root.
    pub parent: Option<ConceptId>,
    /// The English name shown to patrons.
    pub label: String,
    /// The Thema codes this concept stands for. A code below one of these
    /// in Thema's tree maps here too unless a deeper concept in the same
    /// facet lists it.
    pub thema: Vec<String>,
}

/// The parsed and validated vocabulary, with the lookup tables the matcher
/// reads.
#[derive(Debug)]
pub struct Vocabulary {
    /// The vocabulary file's format version.
    pub(crate) version: u32,
    /// Every concept, in file order. Indexes into this vector are the
    /// crate-internal concept handles.
    pub(crate) concepts: Vec<Concept>,
    /// Concept index by id.
    pub(crate) by_id: HashMap<ConceptId, usize>,
    /// Each concept's parent index, parallel to `concepts`.
    pub(crate) parents: Vec<Option<usize>>,
    /// Concepts named by a label key wherever it appears: each concept's own
    /// label, its aliases, and composite aliases (more than one concept).
    pub(crate) aliases: HashMap<String, Vec<usize>>,
    /// Concepts named by a label key only under a label that matched their
    /// parent or another ancestor.
    pub(crate) local_aliases: HashMap<String, Vec<usize>>,
    /// Label keys that say nothing about genre.
    pub(crate) drop_labels: HashSet<String>,
    /// Lower-case raw label prefixes (such as `award:`) that say nothing
    /// about genre.
    pub(crate) drop_prefixes: Vec<String>,
    /// Thema's tree: each code's parent code, or `None` for a top-level
    /// code.
    pub(crate) thema_parents: HashMap<String, Option<String>>,
    /// Thema's English heading for each code.
    pub(crate) thema_headings: HashMap<String, String>,
    /// The concepts that list each Thema code, at most one per facet.
    pub(crate) thema_concepts: HashMap<String, Vec<usize>>,
    /// Thema codes by the label key of their heading, for headings no other
    /// code shares.
    pub(crate) heading_codes: HashMap<String, String>,
    /// The Thema codes EDItEUR maps each BISAC code to.
    pub(crate) bisac: HashMap<String, Vec<String>>,
    /// Single-concept alias keys, for the fuzzy fallback.
    pub(crate) fuzzy_keys: Vec<(String, usize)>,
}

/// The error returned when vocabulary data does not parse or breaks one of
/// the vocabulary's rules.
#[derive(Debug, thiserror::Error)]
pub enum VocabularyError {
    /// The vocabulary file is not valid TOML of the expected shape.
    #[error("vocabulary file does not parse: {0}")]
    Toml(#[from] toml::de::Error),
    /// The vocabulary file declares a format this crate does not read.
    #[error("vocabulary format version {0} is not supported")]
    UnsupportedVersion(u32),
    /// A concept id is malformed.
    #[error(transparent)]
    InvalidId(#[from] InvalidConceptId),
    /// Two concepts share an id.
    #[error("concept {0} is defined twice")]
    DuplicateId(ConceptId),
    /// A concept names a parent that is not defined.
    #[error("concept {concept} names unknown parent {parent}")]
    UnknownParent {
        /// The concept with the bad parent.
        concept: ConceptId,
        /// The parent it names.
        parent: ConceptId,
    },
    /// A concept's parent belongs to another facet.
    #[error("concept {concept} and its parent {parent} are in different facets")]
    ParentInOtherFacet {
        /// The concept with the bad parent.
        concept: ConceptId,
        /// The parent it names.
        parent: ConceptId,
    },
    /// A concept sits deeper than three levels, or its parents form a loop.
    #[error("concept {0} is more than three levels deep (or its parents loop)")]
    TooDeep(ConceptId),
    /// A concept lists a Thema code that Thema does not define.
    #[error("concept {concept} lists unknown Thema code {code}")]
    UnknownThemaCode {
        /// The concept listing the code.
        concept: ConceptId,
        /// The code.
        code: String,
    },
    /// Two concepts in one facet list the same Thema code.
    #[error("Thema code {code} is listed by {first} and {second} in one facet")]
    DuplicateThemaCode {
        /// The code.
        code: String,
        /// The first concept listing it.
        first: ConceptId,
        /// The second concept listing it.
        second: ConceptId,
    },
    /// A label normalizes to nothing.
    #[error("{owner} has an alias with no letters or digits")]
    EmptyAlias {
        /// The concept or composite alias text that owns the alias.
        owner: String,
    },
    /// One label key names two different targets.
    #[error("label {key:?} names both {first} and {second}")]
    AliasCollision {
        /// The label key.
        key: String,
        /// The first target, as concept ids joined by `+`.
        first: String,
        /// The second target, as concept ids joined by `+`.
        second: String,
    },
    /// A composite alias names an unknown concept or fewer than two.
    #[error("composite alias {0:?} must name at least two known concepts")]
    BadComposite(String),
    /// A line of a generated data table is malformed.
    #[error("{table} line {line} is malformed")]
    MalformedTable {
        /// The table's file name.
        table: &'static str,
        /// The 1-based line number.
        line: usize,
    },
}

/// The vocabulary file as written, before validation.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    /// The file's format version.
    version: u32,
    /// Labels and prefixes that say nothing about genre.
    #[serde(default)]
    drop: RawDrop,
    /// The concepts.
    #[serde(rename = "concept", default)]
    concepts: Vec<RawConcept>,
    /// Composite aliases.
    #[serde(rename = "alias", default)]
    aliases: Vec<RawAlias>,
}

/// The `[drop]` table as written.
#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct RawDrop {
    /// Whole labels to drop.
    #[serde(default)]
    labels: Vec<String>,
    /// Raw label prefixes to drop.
    #[serde(default)]
    prefixes: Vec<String>,
}

/// One `[[concept]]` as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConcept {
    /// The id text.
    id: String,
    /// The facet.
    facet: Facet,
    /// The parent id text.
    parent: Option<String>,
    /// The patron-facing label.
    label: String,
    /// Listed Thema codes.
    #[serde(default)]
    thema: Vec<String>,
    /// Labels naming the concept anywhere.
    #[serde(default)]
    aliases: Vec<String>,
    /// Labels naming the concept under an ancestor's label.
    #[serde(default)]
    local_aliases: Vec<String>,
}

/// One `[[alias]]` (composite) as written.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAlias {
    /// The combined label.
    text: String,
    /// The ids of the concepts it names.
    concepts: Vec<String>,
}

impl Vocabulary {
    /// Returns the vocabulary compiled into this crate.
    ///
    /// The bundled data is parsed once, on first use.
    ///
    /// # Returns
    ///
    /// The shared bundled vocabulary.
    ///
    /// # Panics
    ///
    /// Never in a released build: the `bundled_vocabulary_is_valid` test
    /// parses the same compiled-in data.
    pub fn bundled() -> &'static Vocabulary {
        /// The parsed bundled vocabulary.
        static BUNDLED: OnceLock<Vocabulary> = OnceLock::new();
        BUNDLED.get_or_init(|| {
            // The data is compiled in and validated by a unit test, so a
            // failure here is a build defect, not a runtime condition.
            #[allow(clippy::expect_used)]
            Vocabulary::parse(VOCABULARY_TOML, THEMA_TSV, BISAC_THEMA_TSV)
                .expect("bundled genre vocabulary is valid")
        })
    }

    /// Parses and validates vocabulary data.
    ///
    /// # Arguments
    ///
    /// * `vocabulary_toml` - The vocabulary file.
    /// * `thema_tsv` - Thema's codes, parents and headings, one
    ///   `code<TAB>parent<TAB>heading` row per line, `#` comments allowed.
    /// * `bisac_thema_tsv` - BISAC-to-Thema pairs, one
    ///   `bisac<TAB>thema,thema` row per line, `#` comments allowed.
    ///
    /// # Returns
    ///
    /// The vocabulary with its lookup tables built.
    ///
    /// # Errors
    ///
    /// [`VocabularyError`] when a file does not parse or the vocabulary
    /// breaks a rule: duplicate or malformed ids, unknown or cross-facet
    /// parents, trees deeper than three levels, unknown or doubly listed
    /// Thema codes, empty aliases, or one label naming two targets.
    pub fn parse(
        vocabulary_toml: &str,
        thema_tsv: &str,
        bisac_thema_tsv: &str,
    ) -> Result<Vocabulary, VocabularyError> {
        let raw: RawFile = toml::from_str(vocabulary_toml)?;
        if raw.version != SUPPORTED_VERSION {
            return Err(VocabularyError::UnsupportedVersion(raw.version));
        }
        let (thema_parents, thema_headings) = parse_thema(thema_tsv)?;
        let bisac = parse_bisac(bisac_thema_tsv)?;

        let mut concepts = Vec::with_capacity(raw.concepts.len());
        let mut by_id = HashMap::with_capacity(raw.concepts.len());
        for (index, rc) in raw.concepts.iter().enumerate() {
            let id = ConceptId::parse(&rc.id)?;
            if by_id.insert(id.clone(), index).is_some() {
                return Err(VocabularyError::DuplicateId(id));
            }
            let parent = rc.parent.as_deref().map(ConceptId::parse).transpose()?;
            concepts.push(Concept {
                id,
                facet: rc.facet,
                parent,
                label: rc.label.clone(),
                thema: rc.thema.clone(),
            });
        }

        let mut parents = Vec::with_capacity(concepts.len());
        for concept in &concepts {
            let parent = match &concept.parent {
                None => None,
                Some(parent) => {
                    let Some(&p) = by_id.get(parent) else {
                        return Err(VocabularyError::UnknownParent {
                            concept: concept.id.clone(),
                            parent: parent.clone(),
                        });
                    };
                    if concepts[p].facet != concept.facet {
                        return Err(VocabularyError::ParentInOtherFacet {
                            concept: concept.id.clone(),
                            parent: parent.clone(),
                        });
                    }
                    Some(p)
                }
            };
            parents.push(parent);
        }
        for (index, concept) in concepts.iter().enumerate() {
            let mut depth = 1;
            let mut at = parents[index];
            while let Some(p) = at {
                depth += 1;
                if depth > MAX_DEPTH {
                    return Err(VocabularyError::TooDeep(concept.id.clone()));
                }
                at = parents[p];
            }
        }

        let mut thema_concepts: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, concept) in concepts.iter().enumerate() {
            for code in &concept.thema {
                if !thema_headings.contains_key(code) {
                    return Err(VocabularyError::UnknownThemaCode {
                        concept: concept.id.clone(),
                        code: code.clone(),
                    });
                }
                let listed = thema_concepts.entry(code.clone()).or_default();
                if let Some(&other) = listed.iter().find(|&&o| concepts[o].facet == concept.facet) {
                    return Err(VocabularyError::DuplicateThemaCode {
                        code: code.clone(),
                        first: concepts[other].id.clone(),
                        second: concept.id.clone(),
                    });
                }
                listed.push(index);
            }
        }

        let mut aliases: HashMap<String, Vec<usize>> = HashMap::new();
        let mut local_aliases: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, (concept, rc)) in concepts.iter().zip(&raw.concepts).enumerate() {
            for text in std::iter::once(&concept.label).chain(&rc.aliases) {
                let key = label_key(text);
                insert_alias(
                    &mut aliases,
                    &concepts,
                    key,
                    vec![index],
                    concept.id.as_str(),
                )?;
            }
            for text in &rc.local_aliases {
                let key = label_key(text);
                if key.is_empty() {
                    return Err(VocabularyError::EmptyAlias {
                        owner: concept.id.to_string(),
                    });
                }
                let entry = local_aliases.entry(key.clone()).or_default();
                if let Some(&other) = entry.iter().find(|&&o| parents[o] == parents[index]) {
                    return Err(VocabularyError::AliasCollision {
                        key,
                        first: concepts[other].id.to_string(),
                        second: concept.id.to_string(),
                    });
                }
                entry.push(index);
            }
        }
        for ra in &raw.aliases {
            let mut targets = Vec::with_capacity(ra.concepts.len());
            for id in &ra.concepts {
                let id = ConceptId::parse(id)?;
                let Some(&index) = by_id.get(&id) else {
                    return Err(VocabularyError::BadComposite(ra.text.clone()));
                };
                if !targets.contains(&index) {
                    targets.push(index);
                }
            }
            if targets.len() < 2 {
                return Err(VocabularyError::BadComposite(ra.text.clone()));
            }
            insert_alias(
                &mut aliases,
                &concepts,
                label_key(&ra.text),
                targets,
                &ra.text,
            )?;
        }

        let mut heading_codes = HashMap::new();
        let mut shared_headings = HashSet::new();
        for (code, heading) in &thema_headings {
            for part in heading.split(" / ") {
                let key = label_key(part);
                if key.is_empty() || shared_headings.contains(&key) {
                    continue;
                }
                if heading_codes.insert(key.clone(), code.clone()).is_some() {
                    heading_codes.remove(&key);
                    shared_headings.insert(key);
                }
            }
        }

        let mut fuzzy_keys: Vec<(String, usize)> = aliases
            .iter()
            .filter_map(|(key, targets)| match targets.as_slice() {
                [only] => Some((key.clone(), *only)),
                _ => None,
            })
            .collect();
        fuzzy_keys.sort();

        Ok(Vocabulary {
            version: raw.version,
            concepts,
            by_id,
            parents,
            aliases,
            local_aliases,
            drop_labels: raw.drop.labels.iter().map(|l| label_key(l)).collect(),
            drop_prefixes: raw
                .drop
                .prefixes
                .iter()
                .map(|p| p.trim().to_lowercase())
                .collect(),
            thema_parents,
            thema_headings,
            thema_concepts,
            heading_codes,
            bisac,
            fuzzy_keys,
        })
    }

    /// Returns the vocabulary file's format version.
    ///
    /// # Returns
    ///
    /// The `version` the file declares.
    pub fn version(&self) -> u32 {
        self.version
    }

    /// Returns every concept, in vocabulary file order.
    ///
    /// # Returns
    ///
    /// The concepts; parents may come after their children.
    pub fn concepts(&self) -> &[Concept] {
        &self.concepts
    }

    /// Looks up a concept by id.
    ///
    /// # Arguments
    ///
    /// * `id` - The concept's id.
    ///
    /// # Returns
    ///
    /// The concept, or `None` when the vocabulary has no such id.
    pub fn concept(&self, id: &ConceptId) -> Option<&Concept> {
        self.by_id.get(id).map(|&i| &self.concepts[i])
    }

    /// Lists a concept's ancestors, nearest first.
    ///
    /// # Arguments
    ///
    /// * `id` - The concept's id.
    ///
    /// # Returns
    ///
    /// The parent, then the grandparent; empty for a root or an unknown id.
    pub fn ancestors(&self, id: &ConceptId) -> Vec<&Concept> {
        let mut out = Vec::new();
        let mut at = self.by_id.get(id).and_then(|&i| self.parents[i]);
        while let Some(p) = at {
            out.push(&self.concepts[p]);
            at = self.parents[p];
        }
        out
    }

    /// Lists a concept's direct children.
    ///
    /// # Arguments
    ///
    /// * `id` - The concept's id.
    ///
    /// # Returns
    ///
    /// The children in vocabulary file order; empty for a leaf or an
    /// unknown id.
    pub fn children(&self, id: &ConceptId) -> Vec<&Concept> {
        let Some(&index) = self.by_id.get(id) else {
            return Vec::new();
        };
        self.parents
            .iter()
            .enumerate()
            .filter(|(_, p)| **p == Some(index))
            .map(|(i, _)| &self.concepts[i])
            .collect()
    }

    /// Lists the lookup keys whose label names a concept: its own label and
    /// aliases, and the composite aliases it is one of the targets of.
    /// Aliases that name it only below one parent are left out.
    ///
    /// # Arguments
    ///
    /// * `id` - The concept's id.
    ///
    /// # Returns
    ///
    /// The keys as [`crate::label_key`] writes them, sorted; empty for an
    /// unknown id.
    pub fn label_keys(&self, id: &ConceptId) -> Vec<&str> {
        let Some(index) = self.by_id.get(id) else {
            return Vec::new();
        };
        let mut keys: Vec<&str> = self
            .aliases
            .iter()
            .filter(|(_, targets)| targets.contains(index))
            .map(|(key, _)| key.as_str())
            .collect();
        keys.sort_unstable();
        keys
    }

    /// Returns Thema's English heading for a code.
    ///
    /// # Arguments
    ///
    /// * `code` - A Thema code, such as `FMB`.
    ///
    /// # Returns
    ///
    /// The heading, or `None` for a code Thema does not define.
    pub fn thema_heading(&self, code: &str) -> Option<&str> {
        self.thema_headings.get(code).map(String::as_str)
    }

    /// Tells whether one concept is another or sits below it.
    ///
    /// # Arguments
    ///
    /// * `index` - The possible descendant's index.
    /// * `ancestor` - The possible ancestor's index.
    ///
    /// # Returns
    ///
    /// `true` when `index` is `ancestor` or one of its descendants.
    pub(crate) fn is_within(&self, index: usize, ancestor: usize) -> bool {
        let mut at = Some(index);
        while let Some(i) = at {
            if i == ancestor {
                return true;
            }
            at = self.parents[i];
        }
        false
    }
}

/// Adds one alias key to the global alias table.
///
/// # Arguments
///
/// * `aliases` - The table being built.
/// * `concepts` - Every concept, to name collisions.
/// * `key` - The alias's label key.
/// * `targets` - The concept indexes the alias names.
/// * `owner` - The concept id or composite text, to name an empty alias.
///
/// # Errors
///
/// [`VocabularyError::EmptyAlias`] for an empty key, and
/// [`VocabularyError::AliasCollision`] when the key already names other
/// concepts. A concept repeating one of its own keys is allowed.
fn insert_alias(
    aliases: &mut HashMap<String, Vec<usize>>,
    concepts: &[Concept],
    key: String,
    targets: Vec<usize>,
    owner: &str,
) -> Result<(), VocabularyError> {
    if key.is_empty() {
        return Err(VocabularyError::EmptyAlias {
            owner: owner.to_owned(),
        });
    }
    match aliases.get(&key) {
        Some(existing) if *existing == targets => Ok(()),
        Some(existing) => {
            let names = |list: &[usize]| {
                list.iter()
                    .map(|&i| concepts[i].id.as_str())
                    .collect::<Vec<_>>()
                    .join("+")
            };
            Err(VocabularyError::AliasCollision {
                first: names(existing),
                second: names(&targets),
                key,
            })
        }
        None => {
            aliases.insert(key, targets);
            Ok(())
        }
    }
}

/// The two Thema tables: each code's parent, and each code's heading.
type ThemaTables = (HashMap<String, Option<String>>, HashMap<String, String>);

/// Parses the generated Thema table.
///
/// # Arguments
///
/// * `tsv` - `code<TAB>parent<TAB>heading` rows, `#` comment lines allowed.
///
/// # Returns
///
/// Each code's parent (`None` when the parent column is empty) and heading.
///
/// # Errors
///
/// [`VocabularyError::MalformedTable`] for a row without three columns or
/// with an empty code.
fn parse_thema(tsv: &str) -> Result<ThemaTables, VocabularyError> {
    let mut parents = HashMap::new();
    let mut headings = HashMap::new();
    for (number, line) in data_lines(tsv) {
        let mut cols = line.split('\t');
        let (Some(code), Some(parent), Some(heading), None) =
            (cols.next(), cols.next(), cols.next(), cols.next())
        else {
            return Err(VocabularyError::MalformedTable {
                table: "thema-en.tsv",
                line: number,
            });
        };
        if code.is_empty() {
            return Err(VocabularyError::MalformedTable {
                table: "thema-en.tsv",
                line: number,
            });
        }
        let parent = (!parent.is_empty()).then(|| parent.to_owned());
        parents.insert(code.to_owned(), parent);
        headings.insert(code.to_owned(), heading.to_owned());
    }
    Ok((parents, headings))
}

/// Parses the generated BISAC-to-Thema table.
///
/// # Arguments
///
/// * `tsv` - `bisac<TAB>thema,thema` rows, `#` comment lines allowed.
///
/// # Returns
///
/// The Thema codes for each BISAC code.
///
/// # Errors
///
/// [`VocabularyError::MalformedTable`] for a row without exactly two
/// columns or with no Thema code.
fn parse_bisac(tsv: &str) -> Result<HashMap<String, Vec<String>>, VocabularyError> {
    let mut out = HashMap::new();
    for (number, line) in data_lines(tsv) {
        let Some((bisac, thema)) = line.split_once('\t') else {
            return Err(VocabularyError::MalformedTable {
                table: "bisac-thema.tsv",
                line: number,
            });
        };
        let codes: Vec<String> = thema
            .split(',')
            .map(str::trim)
            .filter(|c| !c.is_empty())
            .map(str::to_owned)
            .collect();
        if bisac.is_empty() || codes.is_empty() || thema.contains('\t') {
            return Err(VocabularyError::MalformedTable {
                table: "bisac-thema.tsv",
                line: number,
            });
        }
        out.insert(bisac.to_owned(), codes);
    }
    Ok(out)
}

/// Iterates a generated table's data rows.
///
/// # Arguments
///
/// * `tsv` - The table's text.
///
/// # Returns
///
/// Each non-empty, non-comment line with its 1-based line number.
fn data_lines(tsv: &str) -> impl Iterator<Item = (usize, &str)> {
    tsv.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.trim_end_matches('\r')))
        .filter(|(_, line)| !line.is_empty() && !line.starts_with('#'))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-concept vocabulary file with the given extra TOML appended.
    fn tiny(extra: &str) -> String {
        format!(
            "version = 1\n[[concept]]\nid = \"fantasy\"\nfacet = \"genre\"\nlabel = \"Fantasy\"\nthema = [\"FM\"]\n{extra}"
        )
    }

    /// A Thema table with the codes the small test files use.
    const THEMA: &str =
        "# test\nF\t\tFiction\nFM\tF\tFantasy\nFMB\tFM\tEpic fantasy / high fantasy\n";

    #[test]
    fn bundled_vocabulary_is_valid() {
        let result = Vocabulary::parse(VOCABULARY_TOML, THEMA_TSV, BISAC_THEMA_TSV);
        let vocabulary = match result {
            Ok(v) => v,
            Err(e) => panic!("bundled vocabulary is invalid: {e}"),
        };
        assert_eq!(vocabulary.version(), SUPPORTED_VERSION);
        assert!(vocabulary.concepts().len() > 100);
        assert!(vocabulary.thema_headings.len() > 9000);
        assert!(vocabulary.bisac.len() > 5000);
        let roots = vocabulary
            .concepts()
            .iter()
            .filter(|c| c.facet == Facet::Genre && c.parent.is_none())
            .count();
        assert!((10..=30).contains(&roots), "{roots} genre roots");
    }

    #[test]
    fn bundled_labels_are_in_title_case() {
        const SMALL: [&str; 11] = [
            "a", "an", "and", "for", "in", "of", "on", "or", "the", "to", "with",
        ];
        for concept in Vocabulary::bundled().concepts() {
            for (i, word) in concept.label.split(' ').enumerate() {
                let small = i > 0 && SMALL.contains(&word);
                for part in word.split('-') {
                    let first = part.chars().find(|c| c.is_alphanumeric());
                    let lower = first.is_some_and(char::is_lowercase);
                    assert_eq!(lower, small, "{:?} is not in Title Case", concept.label);
                }
            }
        }
    }

    #[test]
    fn every_bisac_pair_points_at_a_known_thema_code() {
        let vocabulary = Vocabulary::bundled();
        for (bisac, codes) in &vocabulary.bisac {
            for code in codes {
                assert!(
                    vocabulary.thema_headings.contains_key(code),
                    "{bisac} -> {code}"
                );
            }
        }
    }

    #[test]
    fn tree_accessors_walk_the_bundled_vocabulary() {
        let vocabulary = Vocabulary::bundled();
        let fantasy = ConceptId::parse("fantasy").expect("valid id");
        let children = vocabulary.children(&fantasy);
        assert!(children.iter().any(|c| c.id.as_str() == "epic-fantasy"));
        let epic = ConceptId::parse("epic-fantasy").expect("valid id");
        let ancestors = vocabulary.ancestors(&epic);
        assert_eq!(ancestors.first().map(|c| c.id.as_str()), Some("fantasy"));
        assert_eq!(vocabulary.thema_heading("FM"), Some("Fantasy"));
    }

    #[test]
    fn concept_ids_are_kebab_case() {
        assert!(ConceptId::parse("epic-fantasy").is_ok());
        for bad in [
            "",
            "Epic",
            "epic_fantasy",
            "-epic",
            "epic-",
            "epic--fantasy",
            "épique",
        ] {
            assert!(ConceptId::parse(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn rules_are_enforced() {
        let parse = |toml: &str| Vocabulary::parse(toml, THEMA, "");
        assert!(parse(&tiny("")).is_ok());
        assert!(matches!(
            parse(&tiny(
                "[[concept]]\nid = \"fantasy\"\nfacet = \"genre\"\nlabel = \"Again\"\n"
            )),
            Err(VocabularyError::DuplicateId(_))
        ));
        assert!(matches!(
            parse(&tiny("[[concept]]\nid = \"epic\"\nfacet = \"genre\"\nparent = \"nope\"\nlabel = \"Epic\"\n")),
            Err(VocabularyError::UnknownParent { .. })
        ));
        assert!(matches!(
            parse(&tiny("[[concept]]\nid = \"epic\"\nfacet = \"theme\"\nparent = \"fantasy\"\nlabel = \"Epic\"\n")),
            Err(VocabularyError::ParentInOtherFacet { .. })
        ));
        assert!(matches!(
            parse(&tiny(
                "[[concept]]\nid = \"a\"\nfacet = \"genre\"\nparent = \"fantasy\"\nlabel = \"A\"\n\
                 [[concept]]\nid = \"b\"\nfacet = \"genre\"\nparent = \"a\"\nlabel = \"B\"\n\
                 [[concept]]\nid = \"c\"\nfacet = \"genre\"\nparent = \"b\"\nlabel = \"C\"\n"
            )),
            Err(VocabularyError::TooDeep(_))
        ));
        assert!(matches!(
            parse(&tiny(
                "[[concept]]\nid = \"x\"\nfacet = \"genre\"\nlabel = \"X\"\nthema = [\"ZZZ\"]\n"
            )),
            Err(VocabularyError::UnknownThemaCode { .. })
        ));
        assert!(matches!(
            parse(&tiny(
                "[[concept]]\nid = \"x\"\nfacet = \"genre\"\nlabel = \"X\"\nthema = [\"FM\"]\n"
            )),
            Err(VocabularyError::DuplicateThemaCode { .. })
        ));
        assert!(matches!(
            parse(&tiny("[[concept]]\nid = \"x\"\nfacet = \"genre\"\nlabel = \"X\"\naliases = [\"Fantasy\"]\n")),
            Err(VocabularyError::AliasCollision { .. })
        ));
        assert!(matches!(
            parse(&tiny(
                "[[alias]]\ntext = \"solo\"\nconcepts = [\"fantasy\"]\n"
            )),
            Err(VocabularyError::BadComposite(_))
        ));
        assert!(matches!(
            parse(&tiny(
                "[[concept]]\nid = \"x\"\nfacet = \"genre\"\nlabel = \"--\"\n"
            )),
            Err(VocabularyError::EmptyAlias { .. })
        ));
        assert!(matches!(
            Vocabulary::parse("version = 2\n", THEMA, ""),
            Err(VocabularyError::UnsupportedVersion(2))
        ));
        assert!(matches!(
            Vocabulary::parse(&tiny(""), "F\tbroken\n", ""),
            Err(VocabularyError::MalformedTable { line: 1, .. })
        ));
        assert!(matches!(
            Vocabulary::parse(&tiny(""), THEMA, "ABC000000\t\n"),
            Err(VocabularyError::MalformedTable { line: 1, .. })
        ));
    }

    #[test]
    fn shared_thema_headings_are_not_indexed() {
        let thema =
            "F\t\tFiction\nFM\tF\tFantasy\nYFH\tF\tFantasy\nFMB\tFM\tEpic fantasy / high fantasy\n";
        let vocabulary = Vocabulary::parse(&tiny(""), thema, "").expect("valid");
        assert!(!vocabulary.heading_codes.contains_key("fantasy"));
        assert_eq!(
            vocabulary
                .heading_codes
                .get("high fantasy")
                .map(String::as_str),
            Some("FMB")
        );
    }

    #[test]
    fn a_concepts_label_keys_are_its_names_and_the_composites_with_it() {
        let vocabulary = Vocabulary::bundled();
        let id = ConceptId::parse("science-fiction").expect("an id");
        let keys = vocabulary.label_keys(&id);
        for key in ["science fiction", "sci fi", "science fiction and fantasy"] {
            assert!(keys.contains(&key), "{key} in {keys:?}");
        }
        assert!(keys.is_sorted());
        assert!(!keys.contains(&"fantasy"));
        let unknown = ConceptId::parse("no-such-genre").expect("an id");
        assert!(vocabulary.label_keys(&unknown).is_empty());
    }
}
