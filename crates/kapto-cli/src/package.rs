// SPDX-License-Identifier: Apache-2.0

//! `kapto package`: the robot packages Kapto finds, and what identifies
//! each: its ID, version and content hash.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use clap::{Subcommand, ValueEnum};
use kapto_core::{ErrorCode, KaptoError, say};
use kapto_robot::{
    Package, discover, import_package, lint, list_packages, load_package, load_urdf, package_id,
    receive_joint_states, source_hash,
};

use crate::SettingFlags;
use crate::output::{out, outln};

#[derive(Subcommand)]
pub(crate) enum PackageCommand {
    /// List the robot packages in the packages folder (`paths.packages`):
    /// each one's ID, version and content hash.
    List,
    /// Show one robot package: what its package.toml says, its files and
    /// its content hash.
    Show {
        /// A package folder, or the ID of a package in the packages folder.
        package: String,
    },
    /// Make a robot package from a robot description found elsewhere, such
    /// as a vendor's repository: the URDF and every mesh and texture it
    /// names, copied into a new package in the packages folder so each is
    /// found as the URDF names it, with a package.toml, a streams.toml to
    /// fill in and a mapping.toml listing each moving joint.
    Import {
        /// The robot's URDF.
        urdf: PathBuf,
        /// The new package's ID, which is also its folder's name.
        #[arg(long)]
        id: String,
        /// What people call the robot; the URDF's robot name if not given.
        #[arg(long)]
        name: Option<String>,
        /// An argument of a xacro description, `name:=value`, as ROS's
        /// xacro takes it; repeat for each.
        #[arg(long = "arg", value_name = "NAME:=VALUE")]
        args: Vec<String>,
    },
    /// Check a robot package: its files, the robot description and meshes,
    /// the streams and the mapping, reporting every problem with where it is
    /// and what to do. Fails if there are errors; warnings don't.
    Lint {
        /// A package folder, or the ID of a package in the packages folder.
        package: String,
        /// text for people, json for tools.
        #[arg(long, value_enum, default_value_t = LintFormat::Text)]
        format: LintFormat,
    },
    /// Show a robot package in the web UI before its robot sends anything:
    /// the robot's model with each joint swept in turn through its limits,
    /// and the package's lint report. Nothing is received or recorded.
    /// Fails, once stopped, if the package can't be loaded.
    Preview {
        /// A package folder, a ROS description folder, or the ID of either
        /// in the packages folder.
        package: String,
    },
}

/// Previews `package`, as `kapto package preview` does.
#[cfg(feature = "run")]
fn preview(flags: &SettingFlags, package: &str) -> ExitCode {
    crate::preview::preview(flags, package)
}

/// Without `run`, no command is ever run.
#[cfg(not(feature = "run"))]
fn preview(_: &SettingFlags, _: &str) -> ExitCode {
    ExitCode::FAILURE
}

/// How `kapto package lint` reports.
#[derive(Clone, Copy, ValueEnum)]
pub(crate) enum LintFormat {
    Text,
    Json,
}

pub(crate) fn package(flags: &SettingFlags, command: &PackageCommand) -> ExitCode {
    let result = match command {
        PackageCommand::List => list(flags),
        PackageCommand::Show { package } => show(flags, package),
        PackageCommand::Lint { package, format } => return lint_package(flags, package, *format),
        PackageCommand::Preview { package } => return preview(flags, package),
        PackageCommand::Import {
            urdf,
            id,
            name,
            args,
        } => import(flags, urdf, id, name.as_deref(), args),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(errors) => {
            let reports: Vec<String> = errors.iter().map(KaptoError::report).collect();
            say!("{}", reports.join("\n\n"));
            ExitCode::FAILURE
        }
    }
}

/// Lists every package found, then every ROS description folder, which
/// serve makes into a package; any package that couldn't be loaded is
/// reported after, and fails the command.
fn list(flags: &SettingFlags) -> Result<(), Vec<KaptoError>> {
    let (_, deployment) = crate::config::load(flags)?;
    let folder = &deployment.packages_dir.value;
    let (packages, errors) = discover(folder);
    let descriptions = Description::all(folder);
    if packages.is_empty() && errors.is_empty() && descriptions.is_empty() {
        outln!("No robot packages in {}.", folder.display());
        return Ok(());
    }
    let rows: Vec<[String; 4]> = packages
        .iter()
        .map(|package| {
            [
                package.manifest.id.clone(),
                package.manifest.version.clone(),
                package.hash[..12].to_owned(),
                package.folder.display().to_string(),
            ]
        })
        .collect();
    let header = ["ID", "VERSION", "HASH", "FOLDER"].map(str::to_owned);
    let widths: Vec<usize> = (0..3)
        .map(|column| {
            rows.iter()
                .chain([&header])
                .map(|row| row[column].len())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let table = (!rows.is_empty()).then_some(&header);
    for row in table.into_iter().chain(&rows) {
        outln!(
            "{:<w0$}  {:<w1$}  {:<w2$}  {}",
            row[0],
            row[1],
            row[2],
            row[3],
            w0 = widths[0],
            w1 = widths[1],
            w2 = widths[2]
        );
    }
    if !descriptions.is_empty() {
        if table.is_some() {
            outln!();
        }
        outln!("ROS descriptions, made into a package when served (`--package <name>`):");
        for description in &descriptions {
            let name = description
                .folder
                .file_name()
                .unwrap_or_default()
                .to_string_lossy();
            outln!("  {name}  {}", description.urdf.display());
        }
    }
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// Shows the package in a folder, or with an ID in the packages folder.
fn show(flags: &SettingFlags, wanted: &str) -> Result<(), Vec<KaptoError>> {
    let (folder, _) = find(flags, wanted)?;
    out!("{}", describe(&load_package(&folder)?));
    Ok(())
}

/// Imports the robot description at `urdf`, URDF or xacro expanded with
/// `args`, as the package `id` in the packages folder, saying what was
/// copied, what wasn't and why, and what is left to do.
fn import(
    flags: &SettingFlags,
    urdf: &Path,
    id: &str,
    name: Option<&str>,
    args: &[String],
) -> Result<(), Vec<KaptoError>> {
    let args = args
        .iter()
        .map(|arg| {
            arg.split_once(":=")
                .map(|(key, value)| (key.to_owned(), value.to_owned()))
                .ok_or_else(|| {
                    vec![
                        KaptoError::new(ErrorCode::ConfigInvalidValue)
                            .detail(format!("`--arg {arg}`: an argument is `name:=value`")),
                    ]
                })
        })
        .collect::<Result<BTreeMap<_, _>, _>>()?;
    let (_, deployment) = crate::config::load(flags)?;
    let packages = deployment.packages_dir.value;
    // `package://` paths are looked up among the packages, as when Kapto runs.
    let imported = import_package(
        urdf,
        &args,
        std::slice::from_ref(&packages),
        &packages.join(id),
        id,
        name,
    )?;
    let bytes: u64 = imported.copied.iter().map(|(_, bytes)| bytes).sum();
    outln!(
        "Imported {} as the package `{id}` in {}: {} and {} files beside it ({}).",
        urdf.display(),
        imported.folder.display(),
        imported.urdf.display(),
        imported.copied.len(),
        crate::mebibytes(bytes),
    );
    if !imported.left_out.is_empty() {
        outln!(
            "\nLeft out, {} of what it names:\n",
            imported.left_out.len()
        );
        let reports: Vec<String> = imported.left_out.iter().map(KaptoError::report).collect();
        outln!("{}", reports.join("\n\n"));
    }
    outln!(
        "\nNext: declare what the robot sends in {folder}/streams.toml, give each of its {} moving joints the field that drives it in {folder}/mapping.toml, then check it with `kapto package lint {id}`.",
        imported.joints.len(),
        folder = imported.folder.display(),
    );
    Ok(())
}

/// Lints the package in a folder, or with an ID in the packages folder.
fn lint_package(flags: &SettingFlags, wanted: &str, format: LintFormat) -> ExitCode {
    let (folder, packages) = match find(flags, wanted) {
        Ok(found) => found,
        Err(errors) => {
            let reports: Vec<String> = errors.iter().map(KaptoError::report).collect();
            say!("{}", reports.join("\n\n"));
            return ExitCode::FAILURE;
        }
    };
    // `package://` paths are looked up among the packages, and next to
    // this one.
    let mut search = vec![packages];
    search.extend(folder.parent().map(Path::to_path_buf));
    let report = lint(&folder, &search);
    match format {
        LintFormat::Text => out!("{}", report.to_text()),
        LintFormat::Json => outln!("{}", report.to_json()),
    }
    if report.errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// The folder of the package `wanted` names, a folder or an ID in the
/// packages folder, and the packages folder.
pub(crate) fn find(
    flags: &SettingFlags,
    wanted: &str,
) -> Result<(PathBuf, PathBuf), Vec<KaptoError>> {
    let (_, deployment) = crate::config::load(flags)?;
    let packages = deployment.packages_dir.value;
    Ok((find_in(&packages, wanted)?, packages))
}

/// The folder of the package `wanted`: a folder, or the ID of a package in
/// `packages`.
pub(crate) fn find_in(packages: &Path, wanted: &str) -> Result<PathBuf, Vec<KaptoError>> {
    let folder = Path::new(wanted);
    if folder.is_dir() {
        return Ok(folder.to_path_buf());
    }
    // Found by its ID alone: the one wanted is loaded after, which says
    // what is wrong with it, and the others are never read.
    let (found, _) = list_packages(packages);
    let package = found
        .into_iter()
        .find(|package| package.manifest.id == wanted)
        .ok_or_else(|| {
            vec![KaptoError::new(ErrorCode::PackageNotFound).detail(format!(
                "`{wanted}` is neither a folder nor the ID of a package in {}",
                packages.display()
            ))]
        })?;
    Ok(package.folder)
}

/// A ROS description package: a folder without a `package.toml` whose
/// robot is one `.urdf` file, in its `urdf/` folder or at its top.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Description {
    /// The folder.
    pub(crate) folder: PathBuf,
    /// Its URDF.
    pub(crate) urdf: PathBuf,
}

impl Description {
    /// The description in `folder`, if it is one.
    pub(crate) fn in_folder(folder: &Path) -> Option<Self> {
        if folder.join(kapto_config::PACKAGE_FILE).exists() {
            return None;
        }
        let urdfs = |at: &Path| -> Vec<PathBuf> {
            let Ok(entries) = std::fs::read_dir(at) else {
                return Vec::new();
            };
            entries
                .filter_map(Result::ok)
                .map(|entry| entry.path())
                .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "urdf"))
                .collect()
        };
        let mut found = urdfs(&folder.join("urdf"));
        if found.is_empty() {
            found = urdfs(folder);
        }
        match <[PathBuf; 1]>::try_from(found) {
            Ok([urdf]) => Some(Self {
                folder: folder.to_path_buf(),
                urdf,
            }),
            Err(_) => None,
        }
    }

    /// The description `wanted` names: a folder, or a folder's name in
    /// `packages`.
    pub(crate) fn named(packages: &Path, wanted: &str) -> Option<Self> {
        let given = Path::new(wanted);
        let folder = if given.is_dir() {
            given.to_path_buf()
        } else {
            packages.join(wanted)
        };
        Self::in_folder(&folder)
    }

    /// Every description in `packages`, by folder name.
    pub(crate) fn all(packages: &Path) -> Vec<Self> {
        let Ok(entries) = std::fs::read_dir(packages) else {
            return Vec::new();
        };
        let mut found: Vec<Self> = entries
            .filter_map(Result::ok)
            .filter_map(|entry| Self::in_folder(&entry.path()))
            .collect();
        found.sort_by(|a, b| a.folder.cmp(&b.folder));
        found
    }

    /// The package made from it in `data`, as from `--urdf`: its meshes
    /// are looked for beside it, among the packages next to it (for
    /// `package://` paths) and in `mesh_path`.
    pub(crate) fn made(
        &self,
        mesh_path: &[PathBuf],
        data: &Path,
    ) -> Result<PathBuf, Vec<KaptoError>> {
        let mut search = vec![self.folder.clone()];
        search.extend(self.folder.parent().map(Path::to_path_buf));
        search.extend(mesh_path.iter().cloned());
        made_from_urdf(&self.urdf, &search, data)
    }
}

/// How long `/joint_states` is listened to, making a package from a URDF,
/// to learn its rate.
const LISTEN: std::time::Duration = std::time::Duration::from_secs(3);

/// The rate a package made from a URDF declares when nothing is heard: a
/// fast robot's, so capture's buffers have room for any.
const UNHEARD_RATE_HZ: u32 = 1000;

/// The package made from the robot description at `urdf`, found through
/// `search_paths`, in `data`'s `packages/` folder: made there as `kapto
/// package import` makes one, receiving the robot's ROS 2 joint states,
/// and made again only when the URDF or a file it names changes. What it
/// was made from is kept beside it, as `<id>.source`; a package there
/// that wasn't made so is never written over.
pub(crate) fn made_from_urdf(
    urdf: &Path,
    search_paths: &[PathBuf],
    data: &Path,
) -> Result<PathBuf, Vec<KaptoError>> {
    let id = package_id(&load_urdf(urdf, search_paths)?.name);
    let made = data.join("packages");
    let folder = made.join(&id);
    let source = made.join(format!("{id}.source"));
    let hash = source_hash(urdf, search_paths)?;
    let recorded = std::fs::read_to_string(&source).ok();
    if folder.is_dir() && recorded.as_deref() == Some(hash.as_str()) {
        return Ok(folder);
    }
    if folder.exists() && recorded.is_none() {
        return Err(vec![
            KaptoError::new(ErrorCode::PackageImportExists).detail(format!(
                "{} wasn't made from a URDF by Kapto, so it isn't replaced",
                folder.display()
            )),
        ]);
    }
    let unwritable = |path: &Path, error: std::io::Error| {
        vec![
            KaptoError::new(ErrorCode::PackageUnreadable)
                .detail(format!("can't write {}: {error}", path.display())),
        ]
    };
    // Made beside it first, so one left half made by a crash is never
    // taken for it.
    let making = made.join(format!("{id}.making"));
    if making.exists() {
        std::fs::remove_dir_all(&making).map_err(|error| unwritable(&making, error))?;
    }
    let imported = import_package(urdf, &BTreeMap::new(), search_paths, &making, &id, None)?;
    let heard = crate::topics::heard_rate("/joint_states", "sensor_msgs/msg/JointState", LISTEN);
    receive_joint_states(&imported, heard.unwrap_or(UNHEARD_RATE_HZ))?;
    for left_out in &imported.left_out {
        say!("warning: {}", left_out.report());
    }
    if folder.exists() {
        std::fs::remove_dir_all(&folder).map_err(|error| unwritable(&folder, error))?;
    }
    std::fs::rename(&making, &folder).map_err(|error| unwritable(&folder, error))?;
    std::fs::write(&source, &hash).map_err(|error| unwritable(&source, error))?;
    let rate = match heard {
        Some(rate) => format!("heard publishing {rate} a second"),
        None => format!(
            "nothing heard publishing while it was made, so declared at {UNHEARD_RATE_HZ} a second: correct `rate_hz` in {} if the robot publishes at another rate",
            folder.join("streams.toml").display()
        ),
    };
    say!(
        "Made the robot package {id} from {} in {}: it receives the robot's ROS 2 joint states on /joint_states, {rate}.",
        urdf.display(),
        folder.display()
    );
    Ok(folder)
}

/// A package as `kapto package show` prints it.
fn describe(package: &Package) -> String {
    let manifest = &package.manifest;
    let mut text = format!("{} {}", manifest.id, manifest.version);
    if let Some(name) = &manifest.name {
        let _ = write!(text, ": {name}");
    }
    if let Some(vendor) = &manifest.vendor {
        let _ = write!(text, " ({vendor})");
    }
    text.push('\n');
    if let Some(description) = &manifest.description {
        let _ = writeln!(text, "{description}");
    }
    let _ = write!(
        text,
        "\nFolder:   {}\nHash:     {}\nRobot:    {}\nStreams:  {}\nMapping:  {}\n",
        package.folder.display(),
        package.hash,
        manifest.urdf.display(),
        manifest.streams.display(),
        manifest.mapping.display()
    );
    if let Some(contact) = &manifest.contact {
        let _ = writeln!(text, "Contact:  {contact}");
    }
    text.push_str("\nFiles (SHA-256, bytes, path):\n");
    for file in &package.files {
        let _ = writeln!(text, "  {}  {:>9}  {}", file.sha256, file.bytes, file.path);
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_package_wanted_by_id_is_found_though_broken_so_loading_it_says_what_is_wrong() {
        let packages = kapto_testkit::scratch("find-by-id");
        let broken = packages.join("arm");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(
            broken.join("package.toml"),
            "id = \"arm\"\nversion = \"1\"\nurdf = \"gone.urdf\"\n",
        )
        .unwrap();

        assert_eq!(find_in(&packages, "arm").unwrap(), broken);
        let problems = load_package(&broken).unwrap_err();
        assert_eq!(problems[0].code(), ErrorCode::PackageMissingFile);
        let unknown = find_in(&packages, "other").unwrap_err();
        assert_eq!(unknown[0].code(), ErrorCode::PackageNotFound);
    }
}
