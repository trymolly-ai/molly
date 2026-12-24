use super::*;
use serde_json::json;

const MIT_BODY: &str = "Permission is hereby granted, free of charge, to any person obtaining a copy of this \
software, to deal in the Software without restriction.\n\nThe above copyright notice and this permission \
notice shall be included in all copies or substantial portions of the Software.";

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("tpn-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

/// A crate folder holding `files`, and its package entry in `cargo metadata`.
fn package(root: &Path, name: &str, license: &str, source: Option<&str>, files: &[(&str, &str)]) -> Value {
    let dir = root.join(name);
    fs::create_dir_all(&dir).unwrap();
    for (file, text) in files {
        let path = dir.join(file);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, text).unwrap();
    }
    json!({
        "id": format!("{name} 1.0.0"),
        "name": name,
        "version": "1.0.0",
        "license": license,
        "license_file": null,
        "source": source,
        "repository": null,
        "manifest_path": dir.join("Cargo.toml").to_string_lossy(),
    })
}

fn node(id: &str, deps: &[(&str, Option<&str>)]) -> Value {
    let deps: Vec<Value> =
        deps.iter().map(|(d, kind)| json!({ "pkg": format!("{d} 1.0.0"), "dep_kinds": [{ "kind": kind }] })).collect();
    json!({ "id": format!("{id} 1.0.0"), "deps": deps })
}

const CRATES_IO: Option<&str> = Some("registry+https://github.com/rust-lang/crates.io-index");

#[test]
fn windows_packaging_script_checks_out_with_lf_when_autocrlf_is_enabled() {
    let scratch = temp_dir("windows-package-eol");
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let script = "scripts/package-windows.sh";
    let git = |args: &[&str]| {
        let out = std::process::Command::new("git")
            .args(["-c", "core.autocrlf=true"])
            .args(args)
            .current_dir(&scratch)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    let attributes = repo.join(".gitattributes");
    if attributes.is_file() {
        fs::copy(attributes, scratch.join(".gitattributes")).unwrap();
    }
    fs::create_dir_all(scratch.join("scripts")).unwrap();
    fs::copy(repo.join(script), scratch.join(script)).unwrap();
    git(&["add", "--", script]);
    fs::remove_file(scratch.join(script)).unwrap();
    git(&["checkout-index", "--", script]);
    let checked_out = fs::read(scratch.join(script)).unwrap();
    fs::remove_dir_all(&scratch).unwrap();
    assert!(!checked_out.windows(2).any(|bytes| bytes == b"\r\n"), "{script} must check out with LF");
}

#[test]
fn licence_expressions_pass_only_with_an_allowed_choice() {
    for ok in [
        "MIT",
        "MIT OR Apache-2.0",
        "MIT/Apache-2.0",
        "Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT",
        "(MIT OR Apache-2.0) AND Unicode-3.0",
        "ISC AND (Apache-2.0 OR ISC) AND Apache-2.0 AND MIT AND BSD-3-Clause AND (Apache-2.0 OR ISC OR MIT-0)",
        "MIT OR GPL-3.0",
        "MPL-2.0",
    ] {
        assert_eq!(check_license(ok), Ok(()), "{ok}");
    }
    for bad in [
        "GPL-3.0",
        "MIT AND GPL-3.0",
        "AGPL-3.0-only OR SSPL-1.0",
        "Apache-2.0 WITH Classpath-exception-2.0",
        "MIT OR",
        "(MIT",
    ] {
        assert!(check_license(bad).is_err(), "{bad}");
    }
}

#[test]
fn copyright_lines_split_from_the_licence_wording() {
    let text = format!("MIT License\n\nCopyright (c) 2018 Jane Doe\n© 2020 Someone\n\n{MIT_BODY}\n");
    let (holders, body) = split_copyright(&text);
    assert_eq!(holders, vec!["Copyright (c) 2018 Jane Doe", "© 2020 Someone"]);
    assert!(body.starts_with("MIT License") && body.contains("above copyright notice"), "{body}");
    // A licence's own words about copyright notices, and Apache's template line, stay in the text.
    let (holders, _) = split_copyright(
        "copyright notice, this list of conditions\n   Copyright [yyyy] [name of copyright owner]\n(c) You must retain",
    );
    assert!(holders.is_empty(), "{holders:?}");
}

#[test]
fn walks_normal_dependencies_and_writes_each_text_once() {
    let root = temp_dir("walk");
    let packages = vec![
        package(&root, "app", "MIT", None, &[]),
        package(&root, "vendored", "MIT", None, &[]),
        package(
            &root,
            "alpha",
            "MIT",
            CRATES_IO,
            &[("LICENSE", &format!("Copyright (c) 2019 Alpha Devs\n\n{MIT_BODY}"))],
        ),
        package(
            &root,
            "beta",
            "MIT OR Apache-2.0",
            CRATES_IO,
            &[("LICENSE-MIT", &format!("Copyright 2021 Beta\n\n{MIT_BODY}"))],
        ),
        package(&root, "gamma", "MIT", CRATES_IO, &[]),
        package(&root, "testonly", "GPL-3.0", CRATES_IO, &[]),
        package(&root, "buildonly", "GPL-3.0", CRATES_IO, &[]),
    ];
    let meta = json!({
        "packages": packages,
        "resolve": {
            "root": "app 1.0.0",
            "nodes": [
                node("app", &[("vendored", None), ("alpha", None), ("testonly", Some("dev")), ("buildonly", Some("build"))]),
                node("vendored", &[("beta", None), ("gamma", None)]),
                node("alpha", &[]), node("beta", &[]), node("gamma", &[]),
                node("testonly", &[]), node("buildonly", &[]),
            ],
        },
    });
    let graph = collect(&meta, None).expect("only allowed licences ship");
    let names: Vec<&str> = graph.crates.iter().map(|c| c.name.as_str()).collect();
    assert_eq!(names, ["alpha", "beta", "gamma"], "path crates and dev/build dependencies aren't listed");

    let notices = render("Molly", &graph, &[("LICENSE-vendored".to_owned(), "Vendored notice".to_owned())]).unwrap();
    assert!(notices.starts_with("THIRD-PARTY NOTICES\n\nMolly includes"));
    assert!(notices.contains("LICENSE-vendored\n") && notices.contains("Vendored notice"));
    assert_eq!(notices.matches("Permission is hereby granted").count(), 1, "one MIT text for all three:\n{notices}");
    assert!(notices.contains("alpha 1.0.0: Copyright (c) 2019 Alpha Devs"));
    assert!(notices.contains("beta 1.0.0: Copyright 2021 Beta"));
    assert!(notices.contains("gamma 1.0.0 (ships no licence text; used under MIT)"));
    assert!(notices.contains("Rust crates (3)"));
    let _ = fs::remove_dir_all(root);
}

#[test]
fn an_unrecognised_licence_fails_and_names_the_crate() {
    let root = temp_dir("deny");
    let meta = json!({
        "packages": [
            package(&root, "app", "MIT", None, &[]),
            package(&root, "copyleft", "GPL-3.0-only", CRATES_IO, &[("LICENSE", "GNU GENERAL PUBLIC LICENSE")]),
            package(&root, "nolicence", "", CRATES_IO, &[]),
        ],
        "resolve": {
            "root": "app 1.0.0",
            "nodes": [node("app", &[("copyleft", None), ("nolicence", None)]), node("copyleft", &[]), node("nolicence", &[])],
        },
    });
    let err = collect(&meta, None).unwrap_err();
    assert!(err.contains("copyleft 1.0.0") && err.contains("GPL-3.0-only"), "{err}");
    assert!(err.contains("nolicence 1.0.0 declares no SPDX licence"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_crate_with_no_text_anywhere_fails() {
    let root = temp_dir("notext");
    let meta = json!({
        "packages": [package(&root, "app", "MIT", None, &[]), package(&root, "bare", "Zlib", CRATES_IO, &[])],
        "resolve": { "root": "app 1.0.0", "nodes": [node("app", &[("bare", None)]), node("bare", &[])] },
    });
    let graph = collect(&meta, None).unwrap();
    let err = render("Molly", &graph, &[]).unwrap_err();
    assert!(err.contains("bare 1.0.0 (Zlib)"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn a_file_that_only_names_the_licence_still_needs_its_text() {
    let root = temp_dir("noticeonly");
    let packages = vec![
        package(&root, "app", "MIT", None, &[]),
        package(
            &root,
            "alpha",
            "MIT",
            CRATES_IO,
            &[("LICENSE", &format!("Copyright (c) 2019 Alpha Devs\n\n{MIT_BODY}"))],
        ),
        package(
            &root,
            "named",
            "MIT OR Apache-2.0",
            CRATES_IO,
            &[("COPYRIGHT", "Copyright 2020 Named\n\nLicensed under MIT or Apache-2.0, at your option.")],
        ),
    ];
    let meta = json!({
        "packages": packages,
        "resolve": {
            "root": "app 1.0.0",
            "nodes": [node("app", &[("alpha", None), ("named", None)]), node("alpha", &[]), node("named", &[])],
        },
    });
    let notices = render("Molly", &collect(&meta, None).unwrap(), &[]).unwrap();
    assert!(notices.contains("named 1.0.0: Copyright 2020 Named (ships no licence text; used under MIT)"), "{notices}");

    // With no full text of any of its licences in the graph, it fails like a crate with no files.
    let meta = json!({
        "packages": [package(&root, "app", "MIT", None, &[]), package(&root, "zl", "Zlib", CRATES_IO, &[("LICENSE", "Licensed under the Zlib licence.")])],
        "resolve": { "root": "app 1.0.0", "nodes": [node("app", &[("zl", None)]), node("zl", &[])] },
    });
    let err = render("Molly", &collect(&meta, None).unwrap(), &[]).unwrap_err();
    assert!(err.contains("zl 1.0.0 (Zlib)"), "{err}");
    let _ = fs::remove_dir_all(root);
}

#[test]
fn bundled_asset_notice_paths_use_forward_slashes() {
    let root = temp_dir("asset-path");
    let nested = root.join("assets").join("fonts");
    fs::create_dir_all(&nested).unwrap();
    fs::write(nested.join("OFL.txt"), MIT_BODY).unwrap();
    let assets = asset_licences(&root);
    fs::remove_dir_all(&root).unwrap();
    assert_eq!(assets[0].0, "assets/fonts/OFL.txt");
}

#[test]
fn git_crates_find_the_repo_licence_notices_and_bundled_fonts() {
    let root = temp_dir("git");
    let checkout = root.join("rune-abc").join("38e0c24");
    fs::create_dir_all(checkout.join("crates")).unwrap();
    fs::write(checkout.join(".cargo-ok"), "").unwrap();
    fs::write(checkout.join("LICENSE"), format!("Copyright (c) 2026 Anomaly\n\n{MIT_BODY}")).unwrap();
    fs::write(checkout.join("THIRD_PARTY_NOTICES.md"), "# Third-Party Notices\nKaTeX fonts").unwrap();
    let git = Some("git+https://github.com/anomalyco/rune?rev=38e0c24#38e0c24");
    let font = "Copyright (c) 2016 The Inter Project Authors\nThis Font Software is licensed under the SIL Open Font License, Version 1.1.";
    let meta = json!({
        "packages": [
            package(&root, "app", "MIT", None, &[]),
            package(&checkout.join("crates"), "rune", "MIT", git, &[("assets/Inter-LICENSE.txt", font), ("assets/Inter-Regular.ttf", "x")]),
            package(&checkout.join("crates"), "rune-kit", "MIT", git, &[]),
        ],
        "resolve": {
            "root": "app 1.0.0",
            "nodes": [node("app", &[("rune", None), ("rune-kit", None)]), node("rune", &[]), node("rune-kit", &[])],
        },
    });
    let graph = collect(&meta, None).unwrap();
    assert_eq!(graph.repo_notices.len(), 1, "one repo's notices, once");
    let notices = render("Molly", &graph, &[]).unwrap();
    assert!(notices.contains("anomalyco/rune: THIRD_PARTY_NOTICES.md") && notices.contains("KaTeX fonts"));
    assert!(
        notices.contains("Bundled with rune 1.0.0: assets/Inter-LICENSE.txt")
            && notices.contains("SIL Open Font License")
    );
    assert!(notices.contains("rune 1.0.0: Copyright (c) 2026 Anomaly"));
    assert!(notices.contains("rune-kit 1.0.0: Copyright (c) 2026 Anomaly"));
    assert!(!notices.contains("Inter-Regular.ttf"));
    let _ = fs::remove_dir_all(root);
}
