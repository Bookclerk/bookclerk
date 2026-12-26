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
        purl: None,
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
    assert!(text.contains(FDK_EXCEPTION));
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
    let err = require_license_files(dir.path()).unwrap_err();
    assert!(err.to_string().contains(SBOM_FILE), "{err}");
    let sbom = sbom::render("bookclerk", &[], "1").unwrap();
    fs::write(dir.path().join(SBOM_FILE), sbom).unwrap();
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

/// Writes `text` to `path` under `root`, with its folders.
fn put(root: &Path, path: &str, text: &str) {
    let path = root.join(path);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A small workspace: a program `app` that links the third-party crate
/// `helper`, a component that comes with it, and a built web app.
fn small_workspace(root: &Path) -> Contents {
    put(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\"]\nexclude = [\"helper\"]\nresolver = \"2\"\n",
    );
    put(
        root,
        "app/Cargo.toml",
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
         [dependencies]\nhelper = { path = \"../helper\" }\n",
    );
    put(root, "app/src/main.rs", "fn main() {}\n");
    put(
        root,
        "helper/Cargo.toml",
        "[package]\nname = \"helper\"\nversion = \"2.0.0\"\nedition = \"2021\"\n\
         license = \"MIT\"\nrepository = \"https://example.com/helper\"\n",
    );
    put(root, "helper/src/lib.rs", "");
    put(root, "helper/LICENSE", &terms("helper-terms"));
    put(root, LICENSE_FILE, "the license");
    put(root, TRADEMARK_FILE, "the policy");
    put(
        root,
        COMPONENTS_FILE,
        "[[component]]\nname = \"Engine\"\nlicense = \"MIT\"\nurl = \"https://example.com/engine\"\n\
         with = [\"app\"]\ntexts = [\"engine.txt\"]\n\
         pin = { file = \"pin.json\", key = \"release\" }\n",
    );
    put(root, "engine.txt", "engine-terms");
    put(root, "pin.json", r#"{"release": "v9"}"#);
    put(
        root,
        "ui/dist/third-party-licenses.json",
        r#"[{"name": "widget", "version": "3.0.0", "identifier": "MIT", "text": "widget-terms"}]"#,
    );
    run_cargo(root, &["generate-lockfile", "--offline"]).unwrap();
    Contents {
        packages: vec!["app".to_owned()],
        features: Vec::new(),
    }
}

#[test]
fn a_package_gets_the_licenses_of_what_it_was_built_from() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let contents = small_workspace(root);
    let bundle = root.join("out/bundle");
    write_license_files(root, &bundle, &contents, "1.0.0").unwrap();
    let read = |file: &str| fs::read_to_string(bundle.join(file)).unwrap();
    assert_eq!(read(LICENSE_FILE), "the license");
    assert_eq!(read(TRADEMARK_FILE), "the policy");
    let notices = read(NOTICES_FILE);
    for part in [
        "Bookclerk 1.0.0 is free software",
        "Engine v9\n",
        "helper 2.0.0\n",
        "widget 3.0.0\n",
        "engine-terms",
        "helper-terms",
        "widget-terms",
    ] {
        assert!(notices.contains(part), "no `{part}` in {notices}");
    }
    assert!(!notices.contains("app 0.1.0"), "{notices}");

    let err = write_license_files(root, &root.join("app/.."), &contents, "1.0.0").unwrap_err();
    assert!(err.to_string().contains("folder other than"), "{err}");
    let license = fs::read_to_string(root.join(LICENSE_FILE)).unwrap();
    assert_eq!(license, "the license");

    put(root, "engine.txt", " \n");
    let err = write_license_files(root, &bundle, &contents, "1.0.0").unwrap_err();
    assert!(err.to_string().contains("engine.txt is empty"), "{err}");
    put(root, "engine.txt", "engine-terms");

    fs::remove_file(root.join("ui/dist").join(WEB_LICENSES)).unwrap();
    let err = write_license_files(root, &bundle, &contents, "1.0.0").unwrap_err();
    assert!(err.to_string().contains("build the web app"), "{err}");
}

#[test]
fn the_check_finds_missing_texts_and_leftover_components() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let shipped = [small_workspace(root)];
    let metadata = read_metadata(root).unwrap();
    check_contents(root, &shipped, &[], &metadata).unwrap();
    // The web app is left out until it is built.
    fs::remove_file(root.join("ui/dist").join(WEB_LICENSES)).unwrap();
    check_contents(root, &shipped, &[], &metadata).unwrap();

    let components = fs::read_to_string(root.join(COMPONENTS_FILE)).unwrap();
    let leftover = components.replace("with = [\"app\"]", "with = [\"gone\"]");
    put(root, COMPONENTS_FILE, &leftover);
    let err = check_contents(root, &shipped, &[], &metadata).unwrap_err();
    assert!(err.to_string().contains("lists `Engine`"), "{err}");
    put(root, COMPONENTS_FILE, &components);

    fs::remove_file(root.join("helper/LICENSE")).unwrap();
    let err = check_contents(root, &shipped, &[], &metadata).unwrap_err();
    assert!(err.to_string().contains("helper 2.0.0 ships"), "{err}");
}

#[test]
fn only_code_under_the_gpl_alone_needs_an_exception() {
    let dir = tempfile::tempdir().unwrap();
    let needs = |license: Option<&str>, own: bool| {
        let krate = krate(dir.path(), license, &[]);
        let metadata = Metadata {
            workspace_members: own.then(|| krate.id.clone()).into_iter().collect(),
            packages: Vec::new(),
        };
        needs_exception(&krate, &metadata)
    };
    for license in [
        "GPL-3.0-only",
        "AGPL-3.0-or-later AND GPL-3.0-only",
        "MIT AND (GPL-2.0-only OR GPL-3.0-only)",
    ] {
        assert!(needs(Some(license), true), "{license}");
        assert!(needs(Some(license), false), "{license}");
    }
    // The exception covers this project's code, not another project's.
    assert!(!needs(Some("AGPL-3.0-or-later"), true));
    assert!(needs(Some("AGPL-3.0-or-later"), false));
    for license in ["MIT", "MIT/Apache-2.0", "LGPL-3.0", "GPL-3.0-only OR MIT"] {
        assert!(!needs(Some(license), false), "{license}");
    }
    assert!(!needs(None, false));
}

#[test]
fn the_readme_quotes_the_exception() {
    let readme = fs::read_to_string(workspace().join("README.md")).unwrap();
    let quoted: Vec<&str> = readme
        .lines()
        .filter_map(|line| line.strip_prefix('>').map(str::trim))
        .collect();
    let exception: Vec<&str> = FDK_EXCEPTION.lines().collect();
    assert!(quoted
        .windows(exception.len())
        .any(|part| part == exception));
}

#[test]
fn a_program_can_not_mix_fdk_aac_with_gpl_code() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    small_workspace(root);
    let programs = BTreeSet::from(["app"]);
    let check = |helper: &str| {
        put(
            root,
            "helper/Cargo.toml",
            &format!(
                "[package]\nname = \"helper\"\nversion = \"2.0.0\"\nedition = \"2021\"\n\
                 license = \"{helper}\"\n"
            ),
        );
        run_cargo(root, &["generate-lockfile", "--offline"]).unwrap();
        check_fdk(root, &programs, &read_metadata(root).unwrap())
    };
    // GPL code alone is fine.
    check("GPL-3.0-only").unwrap();

    put(root, "fdk/src/lib.rs", "");
    put(
        root,
        "Cargo.toml",
        "[workspace]\nmembers = [\"app\"]\nexclude = [\"helper\", \"fdk\"]\nresolver = \"2\"\n",
    );
    for fdk in FDK_CRATES {
        put(
            root,
            "fdk/Cargo.toml",
            &format!("[package]\nname = \"{fdk}\"\nversion = \"0.5.0\"\nedition = \"2021\"\n"),
        );
        // A dependency of one system behind a feature counts too.
        put(
            root,
            "app/Cargo.toml",
            &format!(
                "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\
                 [dependencies]\nhelper = {{ path = \"../helper\" }}\n\
                 [target.'cfg(windows)'.dependencies]\n\
                 {fdk} = {{ path = \"../fdk\", optional = true }}\n"
            ),
        );
        check("MIT").unwrap();
        let err = check("GPL-3.0-only").unwrap_err();
        assert!(
            err.to_string()
                .contains(&format!("app links {fdk} and helper")),
            "{err}"
        );
    }
}

#[test]
fn the_desktop_app_is_the_platform_and_the_window() {
    let root = workspace();
    let platform = Contents::platform(&root, &[]).unwrap();
    let desktop = Contents::desktop(&root).unwrap();
    for package in &platform.packages {
        assert!(desktop.packages.contains(package), "{package}");
    }
    assert!(desktop.packages.iter().any(|name| name == DESKTOP_CRATE));
    let window = format!("{DESKTOP_CRATE}/window");
    assert!(desktop.features.contains(&window));
    assert!(!platform.features.contains(&window));
}

/// A plugin in `dir` of a [`small_workspace`]; `package` is set for a
/// native one.
fn guest(root: &Path, dir: &str, package: Option<&str>) -> DiscoveredGuest {
    DiscoveredGuest {
        id: "thing".to_owned(),
        kind: "integration".to_owned(),
        dir: root.join(dir),
        rel_dir: dir.to_owned(),
        package: package.map(str::to_owned),
        bin_name: package.map(str::to_owned),
        manifest_name: "plugin.toml".to_owned(),
        runtime: if package.is_some() {
            "native"
        } else {
            "workerd"
        }
        .to_owned(),
    }
}

#[test]
fn a_native_plugin_gets_the_licenses_of_its_crates() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    small_workspace(root);
    let staged = root.join("out/plugin");
    let native = guest(root, "app", Some("app"));
    write_plugin_license_files(root, &staged, &native, "1.0.0").unwrap();
    let notices = fs::read_to_string(staged.join(NOTICES_FILE)).unwrap();
    assert!(notices.contains("helper 2.0.0\n"), "{notices}");
    assert!(notices.contains("Engine v9\n"), "{notices}");
    // The web app is not in a plugin.
    assert!(!notices.contains("widget"), "{notices}");

    let nameless = DiscoveredGuest {
        package: None,
        ..native
    };
    let err = write_plugin_license_files(root, &staged, &nameless, "1.0.0").unwrap_err();
    assert!(err.to_string().contains("no Cargo package"), "{err}");
}

#[test]
fn a_workerd_plugin_gets_the_licenses_of_the_npm_packages_it_bundles() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    small_workspace(root);
    let staged = root.join("out/plugin");
    let bundled = guest(root, "guest", None);
    let write = || write_plugin_license_files(root, &staged, &bundled, "1.0.0");
    let notices = || fs::read_to_string(staged.join(NOTICES_FILE)).unwrap();

    // Development tools and the repository's own linked packages are not in
    // the plugin.
    put(root, "guest/package.json", r#"{"name": "thing-guest"}"#);
    let lock = |more: &str| {
        let text = format!(
            r#"{{"packages": {{
                "": {{"version": "0.1.0"}},
                "node_modules/tool": {{"version": "1.0.0", "dev": true}},
                "node_modules/@own/lib": {{"resolved": "../lib", "link": true}}{more}
            }}}}"#
        );
        put(root, "guest/package-lock.json", &text);
    };
    lock("");
    write().unwrap();
    assert!(
        notices().ends_with("It contains no third-party software.\n"),
        "{}",
        notices()
    );
    require_license_files(&staged).unwrap();

    lock(r#", "node_modules/a/node_modules/@x/part": {"version": "2.1.0"}"#);
    let err = write().unwrap_err();
    assert!(err.to_string().contains("npm package @x/part"), "{err}");
    let list = |version: &str| {
        let text = format!(
            r#"[{{"name": "@x/part", "version": "{version}", "identifier": "MIT", "text": "part-terms"}}]"#
        );
        put(root, "guest/third-party-licenses.json", &text);
    };
    list("2.0.0");
    let err = write().unwrap_err();
    assert!(err.to_string().contains("lists @x/part 2.0.0"), "{err}");
    list("2.1.0");
    write().unwrap();
    assert!(notices().contains("@x/part 2.1.0\n"), "{}", notices());
    assert!(notices().contains("part-terms"), "{}", notices());
    let sbom = fs::read_to_string(staged.join(SBOM_FILE)).unwrap();
    assert!(sbom.contains("pkg:npm/%40x/part@2.1.0"), "{sbom}");
    assert!(sbom.contains(r#""name": "thing""#), "{sbom}");
    assert!(!notices().contains("Engine"), "{}", notices());

    // A hand-kept component can come with a workerd plugin.
    let components = fs::read_to_string(root.join(COMPONENTS_FILE)).unwrap();
    let with_guest = components.replace("\"app\"", "\"thing-guest\"");
    put(root, COMPONENTS_FILE, &with_guest);
    write().unwrap();
    assert!(notices().contains("Engine v9\n"), "{}", notices());
    let metadata = read_metadata(root).unwrap();
    check_contents(root, &[], std::slice::from_ref(&bundled), &metadata).unwrap();
    put(root, "guest/third-party-licenses.json", "[]");
    let err = check_contents(root, &[], &[bundled], &metadata).unwrap_err();
    assert!(format!("{err:#}").contains("lists no packages"), "{err:#}");
}
