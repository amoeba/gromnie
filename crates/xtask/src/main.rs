use anyhow::Result;
use clap::{Parser, Subcommand};
use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

mod client;
mod pcap;

/// Directory holding the iOS XcodeGen project, relative to the repo root.
const IOS_APP_DIR: &str = "ios/Gromnie";

#[derive(Parser)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Build scripts
    Scripts {
        #[command(subcommand)]
        command: ScriptCommands,
    },
    /// Build gromnie-web wasm artifacts
    Web {
        #[command(subcommand)]
        command: WebCommands,
    },
    /// Build the Rust static library for an iOS application
    Ios {
        #[command(subcommand)]
        command: IosCommands,
    },
    /// Run the real game client against a local gromnie-server and control it
    Client(client::ClientArgs),
    /// Inspect an AC network capture (.pcap)
    Pcap {
        /// PCAP file to parse
        file: String,
        /// Include full message payloads as hex
        #[arg(long)]
        raw: bool,
        /// Stop after N messages
        #[arg(long)]
        limit: Option<usize>,
    },
}

#[derive(Subcommand)]
enum ScriptCommands {
    /// Build all scripts
    Build,
    /// Install built scripts to ~/.config/gromnie/scripts
    Install,
}

#[derive(Subcommand)]
enum WebCommands {
    /// Build and package gromnie-web for browser usage
    Build,
}

#[derive(Subcommand)]
enum IosCommands {
    /// Generate the C header and package GromnieCore.xcframework
    BuildCore,
    /// Generate the Xcode project and build the app for the iOS Simulator
    BuildApp,
    /// Generate the Xcode project and run the unit tests on an iOS Simulator
    Test,
}

fn main() -> Result<()> {
    let cli = Cli::parse();

    match cli.command {
        Commands::Scripts { command } => match command {
            ScriptCommands::Build => build_scripts()?,
            ScriptCommands::Install => install_scripts()?,
        },
        Commands::Web { command } => match command {
            WebCommands::Build => build_web()?,
        },
        Commands::Ios { command } => match command {
            IosCommands::BuildCore => build_ios_core()?,
            IosCommands::BuildApp => build_ios_app()?,
            IosCommands::Test => test_ios_app()?,
        },
        Commands::Client(args) => client::run(args)?,
        Commands::Pcap { file, raw, limit } => pcap::inspect(&file, raw, limit)?,
    }

    Ok(())
}

fn require_command(command: &str, install_hint: &str) -> Result<()> {
    // Tools disagree on the version flag (`cbindgen` uses `--version`, while
    // `xcodebuild` uses `-version`), so accept either and keep the output quiet.
    for flag in ["--version", "-version"] {
        if matches!(
            Command::new(command).arg(flag).output(),
            Ok(output) if output.status.success()
        ) {
            return Ok(());
        }
    }
    Err(anyhow::anyhow!(
        "{command} is required. Install it with: {install_hint}"
    ))
}

/// Verify that a tool is installed without assuming it supports a version flag.
///
/// `lipo`, for example, has no `--version`/`-version` flag and exits non-zero
/// for both, so only the ability to spawn the binary is checked.
fn require_binary(command: &str, install_hint: &str) -> Result<()> {
    match Command::new(command).arg("-help").output() {
        Ok(_) => Ok(()),
        Err(_) => Err(anyhow::anyhow!(
            "{command} is required. Install it with: {install_hint}"
        )),
    }
}

fn build_ios_core() -> Result<()> {
    const IOS_TARGETS: [&str; 3] = [
        "aarch64-apple-ios",
        "aarch64-apple-ios-sim",
        "x86_64-apple-ios",
    ];

    println!("Building GromnieCore.xcframework...\n");
    require_command("cbindgen", "cargo install cbindgen")?;
    require_command(
        "xcodebuild",
        "install the full Xcode app and run xcode-select --switch",
    )?;
    require_binary(
        "lipo",
        "install the full Xcode app and run xcode-select --switch",
    )?;
    for target in IOS_TARGETS {
        ensure_rust_target(target)?;
    }

    let project_root = project_root()?;
    let bridge_dir = project_root.join("crates/gromnie-ios-bridge");
    let header = bridge_dir.join("include/gromnie_ios.h");
    let generated_header = project_root.join("target/gromnie-ios/gromnie_ios.h");
    if let Some(parent) = generated_header.parent() {
        fs::create_dir_all(parent)?;
    }
    let cbindgen_status = Command::new("cbindgen")
        .args([
            "--config",
            "cbindgen.toml",
            "--crate",
            "gromnie-ios-bridge",
            "--output",
        ])
        .arg(&generated_header)
        .current_dir(&bridge_dir)
        .status()?;
    if !cbindgen_status.success() {
        return Err(anyhow::anyhow!("cbindgen failed for gromnie-ios-bridge"));
    }
    if fs::read(&header)? != fs::read(&generated_header)? {
        return Err(anyhow::anyhow!(
            "{} is out of date. Run cbindgen (see plan.md) and commit the generated header.",
            header.display()
        ));
    }

    for target in IOS_TARGETS {
        let status = Command::new(cargo_bin()?)
            .args([
                "build",
                "-p",
                "gromnie-ios-bridge",
                "--release",
                "--target",
                target,
            ])
            .current_dir(&project_root)
            .status()?;
        if !status.success() {
            return Err(anyhow::anyhow!("cargo build failed for {target}"));
        }
    }

    let target_dir = project_root.join("target");
    let device_library = target_dir.join("aarch64-apple-ios/release/libgromnie_ios_bridge.a");
    let arm_sim_library = target_dir.join("aarch64-apple-ios-sim/release/libgromnie_ios_bridge.a");
    let intel_sim_library = target_dir.join("x86_64-apple-ios/release/libgromnie_ios_bridge.a");
    let universal_sim_library = target_dir.join("gromnie-ios/libgromnie_ios_bridge_sim.a");
    let universal_sim_parent = universal_sim_library
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid simulator output path"))?;
    fs::create_dir_all(universal_sim_parent)?;

    let lipo_status = Command::new("lipo")
        .args(["-create"])
        .arg(&arm_sim_library)
        .arg(&intel_sim_library)
        .args(["-output"])
        .arg(&universal_sim_library)
        .status()?;
    if !lipo_status.success() {
        return Err(anyhow::anyhow!(
            "lipo failed to create the simulator library"
        ));
    }

    let output = project_root.join("ios/Gromnie/Frameworks/GromnieCore.xcframework");
    if output.exists() {
        fs::remove_dir_all(&output)?;
    }
    let output_parent = output
        .parent()
        .ok_or_else(|| anyhow::anyhow!("invalid XCFramework output path"))?;
    fs::create_dir_all(output_parent)?;
    let xcframework_status = Command::new("xcodebuild")
        .args(["-create-xcframework", "-library"])
        .arg(&device_library)
        .args(["-headers"])
        .arg(bridge_dir.join("include"))
        .args(["-library"])
        .arg(&universal_sim_library)
        .args(["-headers"])
        .arg(bridge_dir.join("include"))
        .args(["-output"])
        .arg(&output)
        .status()?;
    if !xcframework_status.success() {
        return Err(anyhow::anyhow!(
            "xcodebuild failed to create GromnieCore.xcframework"
        ));
    }

    println!("Built {}", output.display());
    Ok(())
}

/// Resolve the cargo that owns the active rustup toolchain. This keeps the
/// nested cross-target builds (for example the iOS staticlib) on the same
/// toolchain that has the platform targets installed, even when a different
/// `cargo` shadows it on `PATH` (for example Homebrew's). Falls back to
/// `cargo` from `PATH`.
fn cargo_bin() -> Result<PathBuf> {
    if let Ok(output) = Command::new("rustup").args(["which", "cargo"]).output()
        && output.status.success()
    {
        let path = String::from_utf8(output.stdout)?;
        let path = path.trim();
        if !path.is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    Ok(PathBuf::from("cargo"))
}

fn build_ios_app() -> Result<()> {
    println!("Building the Gromnie iOS app for the simulator...\n");
    generate_xcode_project()?;
    ensure_xcframework()?;
    let app_dir = project_root()?.join(IOS_APP_DIR);
    run_xcodebuild(&app_dir, "generic/platform=iOS Simulator", "build")
}

fn test_ios_app() -> Result<()> {
    println!("Running the Gromnie iOS unit tests...\n");
    generate_xcode_project()?;
    ensure_xcframework()?;
    let app_dir = project_root()?.join(IOS_APP_DIR);
    let destination = format!("platform=iOS Simulator,id={}", first_iphone_simulator()?);
    run_xcodebuild(&app_dir, &destination, "test")
}

/// Regenerate `ios/Gromnie/Gromnie.xcodeproj` from `project.yml`; the project
/// file is XcodeGen output and is not committed.
fn generate_xcode_project() -> Result<()> {
    require_command("xcodegen", "brew install xcodegen")?;
    let app_dir = project_root()?.join(IOS_APP_DIR);
    let status = Command::new("xcodegen")
        .arg("generate")
        .current_dir(&app_dir)
        .status()?;
    if status.success() {
        println!(
            "✓ Generated {}",
            app_dir.join("Gromnie.xcodeproj").display()
        );
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "xcodegen failed to generate the Xcode project"
        ))
    }
}

/// The app links `GromnieKit` against GromnieCore.xcframework, so require it
/// before building or testing rather than silently failing deep in xcodebuild.
fn ensure_xcframework() -> Result<()> {
    let output = project_root()?.join("ios/Gromnie/Frameworks/GromnieCore.xcframework");
    if output.exists() {
        Ok(())
    } else {
        Err(anyhow::anyhow!(
            "{} is missing. Build it first with `cargo xtask ios build-core`.",
            output.display()
        ))
    }
}

/// Run `xcodebuild` for the Gromnie scheme. `xcodebuild` logs are extremely
/// chatty (one line per compile step), so the output is piped through
/// `xcbeautify` when it is installed, matching the standard
/// `xcodebuild ... | xcbeautify` workflow; otherwise the raw log is shown.
fn run_xcodebuild(app_dir: &Path, destination: &str, action: &str) -> Result<()> {
    require_command(
        "xcodebuild",
        "install the full Xcode app and run xcode-select --switch",
    )?;

    let mut command = Command::new("xcodebuild");
    command
        .args(["-project", "Gromnie.xcodeproj", "-scheme", "Gromnie"])
        .args(["-destination"])
        .arg(destination)
        .arg(action)
        .env("CODE_SIGNING_ALLOWED", "NO")
        .current_dir(app_dir);

    let beautify = Command::new("xcbeautify")
        .arg("--version")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok();

    let succeeded = if beautify {
        let mut xcodebuild = command
            .stdout(Stdio::piped())
            .spawn()
            .map_err(|error| anyhow::anyhow!("failed to start xcodebuild: {error}"))?;
        let stdout = xcodebuild.stdout.take().expect("stdout was piped");
        let formatter_status = Command::new("xcbeautify")
            .stdin(Stdio::from(stdout))
            .status();
        let build_status = xcodebuild.wait()?;
        build_status.success() && formatter_status.is_ok_and(|status| status.success())
    } else {
        command.status()?.success()
    };

    if succeeded {
        println!("✓ xcodebuild {action} succeeded\n");
        Ok(())
    } else {
        Err(anyhow::anyhow!("xcodebuild {action} failed"))
    }
}

/// Pick the first available iPhone simulator (matching CI) and return its UDID.
fn first_iphone_simulator() -> Result<String> {
    let output = Command::new("xcrun")
        .args(["simctl", "list", "devices", "available"])
        .output()
        .map_err(|error| anyhow::anyhow!("failed to list simulators: {error}"))?;
    let devices = String::from_utf8(output.stdout)?;
    for line in devices.lines() {
        if !line.contains("iPhone") {
            continue;
        }
        let Some(open) = line.find('(') else {
            continue;
        };
        let Some(close) = line[open..].find(')') else {
            continue;
        };
        let udid = line[open + 1..open + close].trim();
        if is_udid(udid) {
            println!("✓ Using simulator {udid}");
            return Ok(udid.to_string());
        }
    }
    Err(anyhow::anyhow!(
        "no available iPhone simulator found; install one with `xcodebuild -downloadPlatform iOS`"
    ))
}

fn is_udid(value: &str) -> bool {
    value.len() == 36
        && value
            .bytes()
            .all(|byte| byte.is_ascii_hexdigit() || byte == b'-')
}

fn project_root() -> Result<PathBuf> {
    match env::var("CARGO_MANIFEST_DIR") {
        Ok(manifest_dir) => Ok(std::path::PathBuf::from(manifest_dir)
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Could not determine project root"))?
            .parent()
            .ok_or_else(|| anyhow::anyhow!("Could not determine project root"))?
            .to_path_buf()),
        Err(_) => Ok(env::current_dir()?),
    }
}

fn ensure_rust_target(target: &str) -> Result<()> {
    let output = Command::new("rustup")
        .args(["target", "list", "--installed"])
        .output()?;
    let installed_targets = String::from_utf8(output.stdout)?;

    if installed_targets.lines().any(|line| line.trim() == target) {
        println!("✓ Rust target installed: {target}");
        return Ok(());
    }

    println!("Installing Rust target: {target}");
    let status = Command::new("rustup")
        .args(["target", "add", target])
        .status()?;

    if status.success() {
        println!("✓ Installed Rust target: {target}");
        Ok(())
    } else {
        Err(anyhow::anyhow!("Failed to install Rust target: {target}"))
    }
}

fn ensure_wasm_bindgen() -> Result<()> {
    match Command::new("wasm-bindgen").arg("--version").status() {
        Ok(status) if status.success() => {
            println!("✓ wasm-bindgen CLI detected");
            Ok(())
        }
        Ok(status) => Err(anyhow::anyhow!(
            "wasm-bindgen CLI exists but failed to run (status: {status}). Try reinstalling with: cargo install wasm-bindgen-cli"
        )),
        Err(_) => Err(anyhow::anyhow!(
            "wasm-bindgen CLI is not installed. Install with: cargo install wasm-bindgen-cli"
        )),
    }
}

fn build_web() -> Result<()> {
    println!("Building gromnie-web wasm package...\n");

    ensure_rust_target("wasm32-unknown-unknown")?;
    ensure_wasm_bindgen()?;

    let project_root = project_root()?;
    let web_crate_dir = project_root.join("crates/gromnie-web");
    let out_dir = web_crate_dir.join("pkg");
    let wasm_input = project_root.join("target/wasm32-unknown-unknown/release/gromnie_web.wasm");
    let out_name = "gromnie_web";

    println!("Running cargo build for gromnie-web...");
    let build_status = Command::new("cargo")
        .args([
            "build",
            "-p",
            "gromnie-web",
            "--target",
            "wasm32-unknown-unknown",
            "--release",
        ])
        .current_dir(&project_root)
        .status()?;
    if !build_status.success() {
        return Err(anyhow::anyhow!("cargo build failed for gromnie-web"));
    }

    if !wasm_input.exists() {
        return Err(anyhow::anyhow!(
            "Expected wasm input not found: {}",
            wasm_input.display()
        ));
    }

    fs::create_dir_all(&out_dir)?;

    println!("Running wasm-bindgen...");
    let bindgen_status = Command::new("wasm-bindgen")
        .arg(&wasm_input)
        .args([
            "--target",
            "web",
            "--out-dir",
            out_dir
                .to_str()
                .ok_or_else(|| anyhow::anyhow!("Output path contains invalid UTF-8"))?,
            "--out-name",
            out_name,
        ])
        .status()?;
    if !bindgen_status.success() {
        return Err(anyhow::anyhow!("wasm-bindgen failed"));
    }

    // Generate auto-initializing wrapper module and update package.json
    generate_wrapper_files(&out_dir, out_name)?;

    let js_path = out_dir.join(format!("{out_name}.js"));
    let wasm_path = out_dir.join(format!("{out_name}_bg.wasm"));
    let dts_path = out_dir.join(format!("{out_name}.d.ts"));
    let index_path = out_dir.join("index.mjs");
    let index_dts_path = out_dir.join("index.d.ts");

    println!("\nBuild complete.");
    println!("Artifacts:");
    println!("  {}", index_path.display());
    println!("  {}", js_path.display());
    println!("  {}", wasm_path.display());
    if dts_path.exists() {
        println!("  {}", dts_path.display());
    }
    if index_dts_path.exists() {
        println!("  {}", index_dts_path.display());
    }

    Ok(())
}

/// Write the auto-initializing wrapper module (`index.mjs`), its type
/// declarations (`index.d.ts`), and update `package.json` to point at them.
fn generate_wrapper_files(out_dir: &std::path::Path, out_name: &str) -> Result<()> {
    // index.mjs — auto-initializes the WASM module on import
    let index_mjs = format!(
        "// Auto-initializing wrapper for gromnie-web.\n\
         //\n\
         // Importing from this module automatically initializes the WASM module,\n\
         // so consumers don't need to call `init()` separately:\n\
         //\n\
         //   import {{ GromnieClient }} from \"gromnie-web\";\n\
         //   const client = new GromnieClient(\"wss://example.com/wisp/\");\n\
         //   await client.connect(\"play.example.com\", 9000, \"account\", \"password\");\n\
         //\n\n\
         import init, {{ GromnieClient }} from \"./{out_name}.js\";\n\
         \n\
         await init();\n\
         \n\
         export {{ GromnieClient }};\n"
    );
    fs::write(out_dir.join("index.mjs"), index_mjs)?;

    // index.d.ts — re-export types from the wasm-bindgen generated declarations
    let index_dts = format!(
        "// Type declarations for the auto-initializing gromnie-web wrapper.\n\
         //\n\
         // Re-exports GromnieClient from the wasm-bindgen generated declarations.\n\n\
         export {{ GromnieClient }} from \"./{out_name}.d.ts\";\n"
    );
    fs::write(out_dir.join("index.d.ts"), index_dts)?;

    // Update package.json to point at the wrapper
    let pkg_path = out_dir.join("package.json");
    if pkg_path.exists() {
        let mut pkg = fs::read_to_string(&pkg_path)?;

        // Add index.mjs and index.d.ts to the files array
        pkg = pkg.replace(
            "\"files\": [\n    \"gromnie_web_bg.wasm\"",
            "\"files\": [\n    \"index.mjs\",\n    \"index.d.ts\",\n    \"gromnie_web_bg.wasm\"",
        );

        // Update main and types to point at the wrapper
        pkg = pkg.replace("\"main\": \"gromnie_web.js\"", "\"main\": \"index.mjs\"");
        pkg = pkg.replace(
            "\"types\": \"gromnie_web.d.ts\"",
            "\"types\": \"index.d.ts\"",
        );

        fs::write(&pkg_path, pkg)?;
    }

    Ok(())
}

fn build_scripts() -> Result<()> {
    println!("Building scripts...\n");

    // Check if wasm32-wasip2 target is installed
    let output = Command::new("rustup").args(["target", "list"]).output()?;
    let target_list = String::from_utf8(output.stdout)?;

    if !target_list.contains("wasm32-wasip2 (installed)") {
        println!("Installing wasm32-wasip2 target...");
        Command::new("rustup")
            .args(["target", "add", "wasm32-wasip2"])
            .status()?
            .success()
            .then_some(())
            .ok_or_else(|| anyhow::anyhow!("Failed to install wasm32-wasip2 target"))?;
    }

    // Check if wasm-tools is installed
    if Command::new("wasm-tools")
        .arg("--version")
        .output()
        .is_err()
    {
        return Err(anyhow::anyhow!(
            "wasm-tools is not installed\nInstall with: cargo install wasm-tools"
        ));
    }

    // Get the project root using CARGO_MANIFEST_DIR
    let project_root = project_root()?;

    // Scripts are in ./scripts directory
    let scripts_dir = project_root.join("scripts");
    let output_dir = scripts_dir.join("target/wasm32-wasip2/release");

    // Discover all script directories in scripts/ (exclude special directories)
    let exclude_dirs = ["target", "xtask", ".cargo"];
    let scripts: Vec<_> = fs::read_dir(&scripts_dir)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();

            // Check if it's a directory and has a Cargo.toml
            if !path.is_dir() {
                return None;
            }

            let dir_name = path.file_name()?.to_str()?;

            // Skip excluded directories and hidden directories
            if exclude_dirs.contains(&dir_name) || dir_name.starts_with('.') {
                return None;
            }

            // Check if it has a Cargo.toml
            if !path.join("Cargo.toml").exists() {
                return None;
            }

            // Derive package name from directory name (replace - with _)
            let pkg_name = format!("{}_script", dir_name.replace("-", "_"));

            Some((dir_name.to_string(), pkg_name))
        })
        .collect();

    if scripts.is_empty() {
        return Err(anyhow::anyhow!("No script packages found in workspace"));
    }

    for (script_dir, script_pkg) in scripts {
        let script_name = script_dir.replace("-", "_");

        println!("Building {}...", script_dir);

        // Run cargo build for this script
        let status = Command::new("cargo")
            .args(["build", "--release", "--target", "wasm32-wasip2"])
            .current_dir(scripts_dir.join(&script_dir))
            .status()?;

        if !status.success() {
            return Err(anyhow::anyhow!("Failed to build {}", script_dir));
        }

        // Ensure output directory exists
        fs::create_dir_all(&output_dir)?;

        // Copy the compiled WASM binary
        let src = output_dir.join(format!("{}.wasm", script_pkg));
        let dest = output_dir.join(format!("{}.wasm", script_name));

        if src.exists() {
            fs::copy(&src, &dest)?;
            println!("  ✓ Created {}", dest.display());
        } else {
            return Err(anyhow::anyhow!(
                "WASM binary not found at: {}",
                src.display()
            ));
        }
    }

    println!("\nScripts built successfully!");
    println!("Output directory: {}", output_dir.display());

    // List built files
    if let Ok(entries) = fs::read_dir(&output_dir) {
        let wasm_files: Vec<_> = entries
            .filter_map(|e| {
                e.ok().and_then(|entry| {
                    if entry.path().extension().is_some_and(|ext| ext == "wasm") {
                        Some(entry.path())
                    } else {
                        None
                    }
                })
            })
            .collect();

        if !wasm_files.is_empty() {
            for file in wasm_files {
                if let Ok(metadata) = fs::metadata(&file) {
                    let size = metadata.len();
                    let size_kb = size / 1024;
                    println!("  {} ({} KB)", file.display(), size_kb);
                }
            }
        }
    }

    Ok(())
}

fn install_scripts() -> Result<()> {
    println!("Installing scripts...\n");

    // Get the project root using CARGO_MANIFEST_DIR
    let project_root = project_root()?;

    let src_dir = project_root.join("scripts/target/wasm32-wasip2/release");
    let dest_dir = dirs::config_dir()
        .ok_or_else(|| anyhow::anyhow!("Could not determine config directory"))?
        .join("gromnie")
        .join("scripts");

    // Create destination directory
    fs::create_dir_all(&dest_dir)?;

    // Discover all built script files
    let scripts: Vec<_> = fs::read_dir(&src_dir)?
        .filter_map(|entry| {
            let entry = entry.ok()?;
            let path = entry.path();

            // Only process .wasm files
            if path.extension()?.to_str()? != "wasm" {
                return None;
            }

            // Get the file stem (name without extension)
            let file_name = path.file_stem()?.to_str()?;

            // Skip files ending with _script (those are intermediate builds)
            if file_name.ends_with("_script") {
                return None;
            }

            Some(file_name.to_string())
        })
        .collect();

    if scripts.is_empty() {
        println!("⚠ No scripts found in {}", src_dir.display());
        println!("  Run `cargo xtask scripts build` first");
        return Ok(());
    }

    for script in scripts {
        let src_file = src_dir.join(format!("{}.wasm", script));
        let dest_file = dest_dir.join(format!("{}.wasm", script));

        if !src_file.exists() {
            println!("⚠ Source file not found: {}", src_file.display());
            println!("  Run `cargo xtask scripts build` first");
            continue;
        }

        fs::copy(&src_file, &dest_file)?;
        println!("✓ Installed {} to {}", script, dest_file.display());
    }

    println!("\nScripts installed successfully!");
    println!("Destination: {}", dest_dir.display());

    Ok(())
}
