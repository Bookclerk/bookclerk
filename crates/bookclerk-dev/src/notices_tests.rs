//! Tests of the license files.

use super::*;

/// The workspace this crate is built in.
fn workspace() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A crate unpacked in `dir` with `files`, offered under `license`.
fn krate(dir: &Path, license: Option<&str>, files: &[(&str, &str)]) -> CratePackage {
    for (path, text) in files {
        let path = dir.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    CratePackage {
        id: "registry#thing@1.2.3".to_owned(),
        name: "thing".to_owned(),
        version: "1.2.3".to_owned(),
        license: license.map(str::to_owned),
        authors: vec!["Ada <ada@example.com>".to_owned(), "Grace".to_owned()],
        repository: Some("https://example.com/thing".to_owned()),
        source: Some("registry+https://github.com/rust-lang/crates.io-index".to_owned()),
        manifest_path: dir.join("Cargo.toml"),
    }
}

/// A text of a license's length that begins with the word `name`.
fn terms(name: &str) -> String {
    format!("{name} {}", "terms ".repeat(100))
}

/// The first word of each of the crate's license texts.
fn first_words(krate: &CratePackage) -> Vec<String> {
    let item = crate_item(&workspace(), krate).unwrap();
    let word = |text: &String| text.split_whitespace().next().unwrap().to_owned();
    item.texts.iter().map(word).collect()
}

/// An item with one text.
fn item(name: &str, version: &str, text: &str) -> Item {
    Item {
        name: name.to_owned(),
        version: version.to_owned(),
        license: "MIT".to_owned(),
        url: format!("https://example.com/{name}"),
        copyright: String::new(),
        texts: vec![text.to_owned()],
    }
}

#[test]
fn a_crate_keeps_its_own_texts_and_those_it_vendors() {
    let dir = tempfile::tempdir().unwrap();
    let krate = krate(
        dir.path(),
        Some("MIT"),
        &[
            ("LICENSE", &terms("top")),
            ("vendor/lib/COPYING", "vendored"),
            ("vendor/lib/MODULE_LICENSE_X", ""),
            ("vendor/lib/NOTICE", "notice"),
            ("src/license.rs", "code"),
            ("README.md", "readme"),
        ],
    );
    let item = crate_item(&workspace(), &krate).unwrap();
    assert_eq!(first_words(&krate), ["top", "vendored", "notice"]);
    assert_eq!(item.copyright, "");
    assert_eq!(item.url, "https://crates.io/crates/thing/1.2.3");
}

#[test]
fn a_choice_with_mit_keeps_the_mit_text_only() {
    let (mit, apache) = (terms("mit"), terms("apache"));
    for paths in [
        ["LICENSE-APACHE", "LICENSE-MIT"],
        // The REUSE layout.
        ["LICENSES/Apache-2.0.txt", "LICENSES/MIT.txt"],
    ] {
        let files = [(paths[0], apache.as_str()), (paths[1], mit.as_str())];
        let texts = |license| {
            let dir = tempfile::tempdir().unwrap();
            first_words(&krate(dir.path(), Some(license), &files))
        };
        assert_eq!(texts("MIT OR Apache-2.0"), ["mit"]);
        assert_eq!(texts("MIT AND Apache-2.0"), ["apache", "mit"]);
    }
}

#[test]
fn a_file_that_only_names_missing_texts_gets_the_standard_one() {
    let dir = tempfile::tempdir().unwrap();
    let files = [("COPYING", "See LICENSE-MIT or LICENSE-APACHE.")];
    let krate = krate(dir.path(), Some("MIT OR Apache-2.0"), &files);
    assert_eq!(first_words(&krate), ["See", "MIT"]);
}

#[test]
fn a_crate_without_a_file_gets_the_standard_text_and_its_authors() {
    let dir = tempfile::tempdir().unwrap();
    // Neither a notice nor a vendored library's terms stand in for the
    // crate's own license.
    let files = [("NOTICE", "credits"), ("c/LICENSE", "c lib")];
    let mut krate = krate(dir.path(), Some("MIT/Apache-2.0"), &files);
    let item = crate_item(&workspace(), &krate).unwrap();
    assert_eq!(item.texts.len(), 3);
    assert_eq!(item.texts[..2], ["credits", "c lib"]);
    assert!(item.texts[2].starts_with("MIT License"));
    assert_eq!(item.copyright, "Copyright (c) Ada, Grace");

    krate.authors.clear();
    let item = crate_item(&workspace(), &krate).unwrap();
    assert_eq!(item.copyright, "Copyright (c) the thing authors");

    for license in [Some("Made-Up-1.0"), None] {
        krate.license = license.map(str::to_owned);
        let err = crate_item(&workspace(), &krate).unwrap_err();
        assert!(
            err.to_string().contains("thing 1.2.3 ships no license"),
            "{err}"
        );
    }
}

#[test]
fn a_crate_outside_the_registry_names_its_repository() {
    let dir = tempfile::tempdir().unwrap();
    let mut krate = krate(dir.path(), None, &[("LICENSE", &terms("own"))]);
    krate.source = None;
    let item = crate_item(&workspace(), &krate).unwrap();
    assert_eq!(item.url, "https://example.com/thing");
    assert_eq!(item.license, "see its text");
    krate.repository = None;
    assert!(crate_item(&workspace(), &krate).is_err());
    krate.source = Some("git+https://example.com/fork#abc".to_owned());
    let item = crate_item(&workspace(), &krate).unwrap();
    assert_eq!(item.url, "git+https://example.com/fork#abc");
}

#[test]
fn every_part_of_a_joined_license_needs_a_text() {
    let root = workspace();
    assert_eq!(
        standard_texts(&root, "MIT AND BSD-3-Clause").unwrap().len(),
        2
    );
    assert!(standard_texts(&root, "MIT AND Made-Up-1.0").is_err());
    for (id, _) in STANDARD_TEXTS {
        assert_eq!(standard_texts(&root, id).unwrap().len(), 1, "{id}");
    }
}

#[test]
fn cargo_tree_lines_become_crates() {
    let printed = "a v1.0.0 (/src/a)\nb v2.0.0+c.1 (*)\n\na v1.0.0 (*)\n";
    let crates = parse_tree(printed).unwrap();
    let want = [("a", "1.0.0"), ("b", "2.0.0+c.1")];
    assert_eq!(crates.len(), 2);
    for (name, version) in want {
        assert!(crates.contains(&(name.to_owned(), version.to_owned())));
    }
    assert!(parse_tree("").is_err());
    assert!(parse_tree("something else\n").is_err());
}

#[test]
fn the_notices_list_each_component_and_each_text_once() {
    let mut second = item("beta", "2.0", "Same\r\n  text ");
    second.copyright = "Copyright (c) Beta".to_owned();
    let items = [
        item("alpha", "1.0", "Same text"),
        second,
        item("gamma", "", "Other"),
    ];
    let text = render(&items, "9.9.9", Some("abc123"));
    assert!(text.starts_with(NOTICES_TITLE));
    assert!(text.contains("Bookclerk 9.9.9 "));
    assert!(text.contains("https://github.com/Bookclerk/bookclerk/tree/abc123\n"));
    assert!(
        text.contains("beta 2.0\n    MIT\n    https://example.com/beta\n    Copyright (c) Beta\n")
    );
    assert!(
        text.contains("\nFor:\n  alpha 1.0\n  beta 2.0\n\nSame text\n"),
        "{text}"
    );
    assert!(text.ends_with("\nFor:\n  gamma\n\nOther\n"), "{text}");
    for unknown in [None, Some("")] {
        assert!(render(&items, "9.9.9", unknown).contains("/bookclerk\n\n"));
    }
}

#[test]
fn a_component_ships_with_its_crates_on_its_system() {
    let windows = "x86_64-pc-windows-msvc";
    let linux = "x86_64-unknown-linux-gnu";
    let read = |extra: &str| -> Component {
        toml::from_str(&format!(
            "name = 'x'\nlicense = 'MIT'\nurl = 'https://example.com'\ntexts = []\n{extra}"
        ))
        .unwrap()
    };
    let crates = BTreeSet::from(["a"]);
    assert!(read("").is_in(&crates, linux));
    assert!(read("with = ['b', 'a']").is_in(&crates, linux));
    assert!(!read("with = ['b']").is_in(&crates, linux));
    let loader = read("target_os = 'windows'");
    assert!(loader.is_in(&crates, windows));
    assert!(!loader.is_in(&crates, linux));
    assert!(TargetOs::Linux.matches(linux));
    assert!(TargetOs::Macos.matches("aarch64-apple-darwin"));
}

#[test]
fn every_hand_kept_component_has_its_texts() {
    let root = workspace();
    let mut bare = read_components(&root).unwrap().remove(0);
    bare.texts.clear();
    assert!(bare.into_item(&root).is_err());
    let mut names = BTreeSet::new();
    for component in read_components(&root).unwrap() {
        let item = component.into_item(&root).unwrap();
        assert!(item.url.starts_with("https://"), "{}", item.name);
        assert!(
            names.insert(item.name.clone()),
            "{} is there twice",
            item.name
        );
        if item.name.starts_with("ONNX Runtime") {
            // Its texts are copied from the pinned release.
            assert_eq!(item.version, bookclerk_onnxruntime::pin().unwrap().version);
        }
        if item.name.contains("workerd") {
            assert!(item.version.starts_with('v'), "{}", item.version);
        }
    }
}

#[test]
fn an_npm_package_needs_a_license_text_or_a_known_license() {
    let root = workspace();
    let package = |license: Option<&str>, text: Option<&str>| WebPackage {
        name: "clsx".to_owned(),
        version: "2.0.0".to_owned(),
        identifier: license.map(str::to_owned),
        text: text.map(str::to_owned),
    };
    let own = web_item(&root, package(None, Some("terms"))).unwrap();
    assert_eq!(own.texts, ["terms"]);
    assert_eq!(own.license, "see its text");
    assert_eq!(own.url, "https://www.npmjs.com/package/clsx/v/2.0.0");
    let standard = web_item(&root, package(Some("MIT"), Some(" "))).unwrap();
    assert!(standard.texts[0].starts_with("MIT License"));
    assert_eq!(standard.copyright, "Copyright (c) the clsx authors");
    assert!(web_item(&root, package(None, None)).is_err());
}

#[test]
fn the_built_web_app_lists_its_packages() {
    let dir = tempfile::tempdir().unwrap();
    let err = web_items(dir.path()).unwrap_err();
    assert!(err.to_string().contains("build the web app"), "{err}");
    let dist = dir.path().join("ui/dist");
    fs::create_dir_all(&dist).unwrap();
    let file = dist.join(WEB_LICENSES);
    fs::write(&file, "[]").unwrap();
    assert!(web_items(dir.path()).is_err());
    fs::write(
        &file,
        r#"[{"name":"react","version":"19.0.0","identifier":"MIT","text":"MIT terms"}]"#,
    )
    .unwrap();
    assert_eq!(web_items(dir.path()).unwrap()[0].name, "react");
}

#[test]
fn a_package_without_its_license_files_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for file in [LICENSE_FILE, TRADEMARK_FILE, NOTICES_FILE] {
        let path = dir.path().join(file);
        let err = require_license_files(dir.path()).unwrap_err();
        assert!(err.to_string().contains(file), "{err}");
        fs::write(&path, " \n").unwrap();
        let err = require_license_files(dir.path()).unwrap_err();
        assert!(err.to_string().contains("empty"), "{err}");
        fs::write(&path, "text").unwrap();
    }
    let err = require_license_files(dir.path()).unwrap_err();
    assert!(
        err.to_string().contains("not the generated notices"),
        "{err}"
    );
    fs::write(dir.path().join(NOTICES_FILE), render(&[], "1", None)).unwrap();
    require_license_files(dir.path()).unwrap();
}

#[test]
fn only_workspace_members_are_cargo_packages() {
    let dir = tempfile::tempdir().unwrap();
    let member = krate(dir.path(), None, &[]);
    let metadata = Metadata {
        workspace_members: BTreeSet::from([member.id.clone()]),
        packages: vec![member],
    };
    let wanted = vec!["thing".to_owned(), "an-npm-guest".to_owned()];
    assert_eq!(cargo_packages(&metadata, wanted), ["thing"]);
}
