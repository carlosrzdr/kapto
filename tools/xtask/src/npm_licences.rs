// SPDX-License-Identifier: Apache-2.0

//! The UI's licence check: every npm package in `ui/package-lock.json` is
//! held to the licences `deny.toml` allows for the Rust crates, since what
//! the UI bundles ships inside the binary just as they do. It reads the
//! lockfile, which records each package's licence, so it needs neither
//! Node.js nor Docker.

use std::path::Path;

/// Licences allowed beyond `deny.toml`'s, each only where its reason holds.
struct Exception {
    licence: &'static str,
    /// Whether a package may have it.
    applies: fn(&Package) -> bool,
}

const EXCEPTIONS: &[Exception] = &[
    // The SIL Open Font License of the bundled typefaces: it lets the
    // fonts ship with software under any licence, with their notices and
    // the licence beside them, which NOTICE and ui/FONTS-OFL.txt carry.
    // Only for fonts, which is all it is written for.
    Exception {
        licence: "OFL-1.1",
        applies: |package| package.name.starts_with("@fontsource/"),
    },
    // `lightningcss`, which Vite minifies the CSS with, and its build for
    // each platform: its file-level copyleft covers changes to its own
    // files, and only the build runs it; none of it is in the UI. Another
    // build tool under it, or a platform it adds, needs its own reason.
    Exception {
        licence: "MPL-2.0",
        applies: |package| package.dev && LIGHTNINGCSS.contains(&package.name.as_str()),
    },
];

/// `lightningcss` and its build for each platform, by name.
const LIGHTNINGCSS: &[&str] = &[
    "lightningcss",
    "lightningcss-android-arm64",
    "lightningcss-darwin-arm64",
    "lightningcss-darwin-x64",
    "lightningcss-freebsd-x64",
    "lightningcss-linux-arm-gnueabihf",
    "lightningcss-linux-arm64-gnu",
    "lightningcss-linux-arm64-musl",
    "lightningcss-linux-x64-gnu",
    "lightningcss-linux-x64-musl",
    "lightningcss-win32-arm64-msvc",
    "lightningcss-win32-x64-msvc",
];

/// Packages whose lockfile entry has no licence, because their
/// `package.json` names none, with the one their LICENSE file grants.
const UNDECLARED: &[(&str, &str)] = &[("svelte-toolbelt", "MIT")];

/// One package from the lockfile.
#[derive(Debug)]
struct Package {
    name: String,
    /// The SPDX expression, if the lockfile has one.
    licence: Option<String>,
    /// Only the build and the tests use it; it isn't in the UI.
    dev: bool,
}

/// What breaks the policy, one line each; empty when nothing does.
pub(crate) fn problems(root: &Path) -> Vec<String> {
    let read = |path: &str| {
        std::fs::read_to_string(root.join(path))
            .map_err(|error| format!("can't read {path}: {error}"))
    };
    let allowed = match read("deny.toml").and_then(|text| allowed(&text)) {
        Ok(allowed) => allowed,
        Err(problem) => return vec![problem],
    };
    match read("ui/package-lock.json").and_then(|text| packages(&text)) {
        Ok(packages) => packages
            .iter()
            .filter_map(|package| refused(package, &allowed))
            .collect(),
        Err(problem) => vec![problem],
    }
}

/// The licences `deny.toml` allows.
fn allowed(deny: &str) -> Result<Vec<String>, String> {
    let document: toml_edit::Document<&str> =
        toml_edit::Document::parse(deny).map_err(|error| format!("deny.toml: {error}"))?;
    let list = document
        .get("licenses")
        .and_then(|licenses| licenses.get("allow"))
        .and_then(toml_edit::Item::as_array)
        .ok_or("deny.toml has no [licenses] allow list")?;
    Ok(list
        .iter()
        .filter_map(|licence| licence.as_str())
        .map(str::to_owned)
        .collect())
}

/// Every package the lockfile installs, the UI itself left out.
fn packages(lockfile: &str) -> Result<Vec<Package>, String> {
    let document: serde_json::Value =
        serde_json::from_str(lockfile).map_err(|error| format!("ui/package-lock.json: {error}"))?;
    let entries = document
        .get("packages")
        .and_then(serde_json::Value::as_object)
        .ok_or("ui/package-lock.json has no `packages`: is it lockfile version 2 or later?")?;
    Ok(entries
        .iter()
        .filter(|(path, _)| !path.is_empty())
        .map(|(path, entry)| Package {
            // Nested installs are `node_modules/a/node_modules/b`.
            name: path
                .rsplit("node_modules/")
                .next()
                .unwrap_or(path)
                .to_owned(),
            licence: entry
                .get("license")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned),
            dev: entry
                .get("dev")
                .and_then(serde_json::Value::as_bool)
                .unwrap_or(false),
        })
        .collect())
}

/// Why `package` isn't allowed, or `None` when it is.
fn refused(package: &Package, allowed: &[String]) -> Option<String> {
    let undeclared = UNDECLARED
        .iter()
        .find(|(name, _)| *name == package.name)
        .map(|(_, licence)| *licence);
    let Some(expression) = package.licence.as_deref().or(undeclared) else {
        return Some(format!(
            "{} names no licence; read its LICENSE file and add it to UNDECLARED in tools/xtask/src/npm_licences.rs",
            package.name
        ));
    };
    let permitted = |licence: &str| {
        allowed.iter().any(|allowed| allowed == licence)
            || EXCEPTIONS
                .iter()
                .any(|exception| exception.licence == licence && (exception.applies)(package))
    };
    // SPDX: any one alternative of an OR will do, every part of an AND
    // must be allowed.
    let expression = expression.trim_matches(|c| c == '(' || c == ')');
    let fine = expression.split(" OR ").any(|alternative| {
        alternative.split(" AND ").all(|licence| {
            permitted(licence.trim_matches(|c: char| c == '(' || c == ')' || c.is_whitespace()))
        })
    });
    (!fine).then(|| {
        format!(
            "{} is licensed {expression}, which deny.toml doesn't allow{}",
            package.name,
            if package.dev {
                " (a build or test tool)"
            } else {
                " (bundled into the UI)"
            }
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn package(name: &str, licence: Option<&str>, dev: bool) -> Package {
        Package {
            name: name.to_owned(),
            licence: licence.map(str::to_owned),
            dev,
        }
    }

    fn allowed() -> Vec<String> {
        vec!["MIT".to_owned(), "Apache-2.0".to_owned()]
    }

    #[test]
    fn the_ui_s_packages_keep_to_the_licence_policy() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        assert_eq!(problems(&root), Vec::<String>::new());
    }

    #[test]
    fn a_copyleft_package_bundled_into_the_ui_is_refused() {
        let problem = refused(&package("left", Some("GPL-3.0-only"), false), &allowed()).unwrap();
        assert!(
            problem.contains("left is licensed GPL-3.0-only"),
            "{problem}"
        );
        assert!(problem.contains("bundled into the UI"), "{problem}");
    }

    #[test]
    fn an_exception_holds_only_where_its_reason_does() {
        assert_eq!(
            refused(&package("lightningcss", Some("MPL-2.0"), true), &allowed()),
            None
        );
        assert_eq!(
            refused(
                &package("lightningcss-linux-x64-gnu", Some("MPL-2.0"), true),
                &allowed()
            ),
            None
        );
        assert!(refused(&package("lightningcss", Some("MPL-2.0"), false), &allowed()).is_some());
        for other in ["another-tool", "lightningcss-plugin-foo"] {
            assert!(
                refused(&package(other, Some("MPL-2.0"), true), &allowed()).is_some(),
                "only the build tool it was allowed for, not {other}"
            );
        }
        assert_eq!(
            refused(
                &package("@fontsource/fira-sans", Some("OFL-1.1"), false),
                &allowed()
            ),
            None
        );
        assert!(refused(&package("some-icons", Some("OFL-1.1"), false), &allowed()).is_some());
    }

    #[test]
    fn one_allowed_alternative_of_an_or_is_enough_but_every_part_of_an_and_must_be() {
        assert_eq!(
            refused(
                &package("a", Some("(MIT OR GPL-3.0-only)"), false),
                &allowed()
            ),
            None
        );
        assert!(
            refused(
                &package("b", Some("MIT AND GPL-3.0-only"), false),
                &allowed()
            )
            .is_some()
        );
    }

    #[test]
    fn a_package_naming_no_licence_is_refused_unless_it_is_known() {
        let problem = refused(&package("mystery", None, false), &allowed()).unwrap();
        assert!(problem.contains("mystery names no licence"), "{problem}");
        assert_eq!(
            refused(&package("svelte-toolbelt", None, false), &allowed()),
            None
        );
    }

    #[test]
    fn deny_toml_s_allow_list_is_read() {
        let deny = "[licenses]\nallow = [\n  \"MIT\", # a comment\n  \"ISC\",\n]\n";
        assert_eq!(allowed_from(deny), ["MIT", "ISC"]);
    }

    fn allowed_from(deny: &str) -> Vec<String> {
        super::allowed(deny).unwrap()
    }

    #[test]
    fn nested_installs_are_named_by_their_own_package() {
        let lockfile = r#"{"packages": {"": {"license": "Apache-2.0"},
            "node_modules/a/node_modules/@scope/b": {"license": "MIT", "dev": true}}}"#;
        let packages = packages(lockfile).unwrap();
        assert_eq!(packages.len(), 1);
        assert_eq!(packages[0].name, "@scope/b");
        assert!(packages[0].dev);
    }
}
