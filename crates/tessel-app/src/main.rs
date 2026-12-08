mod app;
mod icon;
mod input;
mod mcp_debounce;
mod mcp_render_worker;
mod project_files;
mod settings;
mod tabs;
mod ui;

use std::fs;
use std::io::{Read, Write};
use std::path::PathBuf;

use settings::AppPaths;
use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::Rotation;
use tracing_subscriber::EnvFilter;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) == Some("mcp") {
        let cli = match parse_mcp_args(&args[2..]) {
            Ok(c) => c,
            Err(err) => {
                eprintln!("Tessel MCP argument error: {err}");
                std::process::exit(2);
            }
        };
        if cli.show_help {
            println!(
                "Usage: tessel mcp [OPTIONS]\n\
                 \n\
                 Options:\n\
                   --export-dir <dir>        Sandbox directory for exports (default: ./exports)\n\
                   --modes <list>            Comma-separated mode-scoped toolsets (all|scene|pixel|voxel|lowpoly|character|camera|viewport|project)\n\
                   --toolsets <list>         Alias for --modes\n\
                   -h, --help                Show this help"
            );
            return;
        }
        let paths = AppPaths::resolve();
        let loader_paths = paths.clone();
        let workspaces = settings::AppSettings::load(&paths).workspaces;
        let mut server = tessel_ai::McpServer::with_tool_modes_and_workspaces(
            cli.export_dir,
            cli.tool_modes,
            workspaces,
        )
        .with_workspace_loader(move || settings::AppSettings::load(&loader_paths).workspaces);
        if let Err(err) = server.run_stdio() {
            eprintln!("Tessel MCP server error: {err}");
            std::process::exit(1);
        }
        return;
    }
    if args.get(1).map(String::as_str) == Some("batch") {
        if let Err(err) = run_batch_cli(&args[2..]) {
            eprintln!("Tessel batch error: {err}");
            std::process::exit(1);
        }
        return;
    }

    let paths = AppPaths::resolve();
    let _log_guard = init_logging(&paths);
    install_panic_hook(&paths);

    if let Err(err) = app::run() {
        tracing::error!("Tessel exited with error: {err}");
        eprintln!("Tessel failed to start: {err}");
        std::process::exit(1);
    }
}

#[derive(Debug, PartialEq)]
struct McpCliArgs {
    export_dir: PathBuf,
    tool_modes: Vec<tessel_ai::ToolMode>,
    show_help: bool,
}

fn parse_mcp_args(args: &[String]) -> Result<McpCliArgs, String> {
    let mut out = McpCliArgs {
        export_dir: std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("exports"),
        tool_modes: Vec::new(),
        show_help: false,
    };
    let mut i = 0usize;
    while i < args.len() {
        let arg = args[i].as_str();
        if arg == "-h" || arg == "--help" {
            out.show_help = true;
            return Ok(out);
        } else if arg == "--export-dir" {
            i += 1;
            let val = args
                .get(i)
                .ok_or_else(|| "missing value for --export-dir".to_string())?;
            if val.trim().is_empty() || val.starts_with('-') {
                return Err(format!("invalid value '{val}' for --export-dir"));
            }
            out.export_dir = PathBuf::from(val);
        } else if let Some(val) = arg.strip_prefix("--export-dir=") {
            if val.trim().is_empty() || val.starts_with('-') {
                return Err(format!("invalid value '{val}' for --export-dir"));
            }
            out.export_dir = PathBuf::from(val);
        } else if arg == "--modes" || arg == "--toolsets" {
            i += 1;
            let val = args
                .get(i)
                .ok_or_else(|| format!("missing value for {arg}"))?;
            let parsed = tessel_ai::parse_tool_modes(val).map_err(|e| e.to_string())?;
            for m in parsed {
                if !out.tool_modes.contains(&m) {
                    out.tool_modes.push(m);
                }
            }
        } else if let Some(val) = arg
            .strip_prefix("--modes=")
            .or_else(|| arg.strip_prefix("--toolsets="))
        {
            let parsed = tessel_ai::parse_tool_modes(val).map_err(|e| e.to_string())?;
            for m in parsed {
                if !out.tool_modes.contains(&m) {
                    out.tool_modes.push(m);
                }
            }
        } else {
            return Err(format!("unknown flag '{arg}' (run `tessel mcp --help`)"));
        }
        i += 1;
    }
    Ok(out)
}

#[derive(Debug, PartialEq)]
struct BatchCliArgs {
    open_path: Option<PathBuf>,
    script_path: Option<String>,
    export_dir: PathBuf,
    save_path: Option<PathBuf>,
    save_format: tessel_ai::BatchSaveFormat,
    export_filename: Option<String>,
    preset: tessel_io::ExportPreset,
    show_help: bool,
}

fn parse_batch_args(args: &[String]) -> Result<BatchCliArgs, String> {
    let mut out = BatchCliArgs {
        open_path: None,
        script_path: None,
        export_dir: std::env::current_dir()
            .unwrap_or_else(|_| PathBuf::from("."))
            .join("exports"),
        save_path: None,
        save_format: tessel_ai::BatchSaveFormat::Auto,
        export_filename: None,
        preset: tessel_io::ExportPreset::Godot4,
        show_help: false,
    };

    let mut i = 0;
    while i < args.len() {
        let flag = args[i].as_str();
        let next_val = |idx: &mut usize, name: &str| -> Result<String, String> {
            *idx += 1;
            args.get(*idx)
                .cloned()
                .ok_or_else(|| format!("missing value for {name}"))
        };
        if let Some(raw_fmt) = flag.strip_prefix("--format=") {
            out.save_format =
                tessel_ai::parse_batch_save_format(raw_fmt).map_err(|e| format!("{e}"))?;
            i += 1;
            continue;
        }
        match flag {
            "-h" | "--help" => {
                out.show_help = true;
                return Ok(out);
            }
            "--open" => out.open_path = Some(PathBuf::from(next_val(&mut i, "--open")?)),
            "--script" => out.script_path = Some(next_val(&mut i, "--script")?),
            "--export-dir" => out.export_dir = PathBuf::from(next_val(&mut i, "--export-dir")?),
            "--save" => out.save_path = Some(PathBuf::from(next_val(&mut i, "--save")?)),
            "--format" => {
                let raw = next_val(&mut i, "--format")?;
                out.save_format =
                    tessel_ai::parse_batch_save_format(&raw).map_err(|e| format!("{e}"))?;
            }
            "--export" => out.export_filename = Some(next_val(&mut i, "--export")?),
            "--preset" => {
                let raw = next_val(&mut i, "--preset")?;
                out.preset = tessel_ai::parse_export_preset(&raw).map_err(|e| format!("{e}"))?;
            }
            other => {
                return Err(format!(
                    "unknown flag '{other}' (run `tessel batch --help`)"
                ))
            }
        }
        i += 1;
    }

    Ok(out)
}

fn run_batch_cli(args: &[String]) -> Result<(), String> {
    let cli = parse_batch_args(args)?;
    if cli.show_help {
        println!(
            "Usage: tessel batch [OPTIONS]\n\
             \n\
             Options:\n\
               --open <path>             Load existing .tessel or .tesselstudio project before running script\n\
               --script <ops.json|->     JSON batch operations file (or '-' for stdin)\n\
               --export-dir <dir>        Sandbox directory for exports (default: ./exports)\n\
               --save <out>              Save resulting .tessel or .tesselstudio project atomically\n\
               --format <asset|studio>   Explicit v3 modular bundle format for --save (asset|studio)\n\
               --export <filename>       Export asset into --export-dir (.glb|.obj|.stl|.vox|.png|.gif)\n\
               --preset <preset>         Export preset: godot4|unity|unreal|threejs|print3d\n\
               -h, --help                Show this help"
        );
        return Ok(());
    }

    const MAX_BATCH_SCRIPT_BYTES: u64 = 16 * 1024 * 1024;
    let operations = match cli.script_path.as_deref() {
        Some("-") => {
            let mut buf = String::new();
            let n = std::io::stdin()
                .take(MAX_BATCH_SCRIPT_BYTES + 1)
                .read_to_string(&mut buf)
                .map_err(|e| format!("failed to read batch script from stdin: {e}"))?;
            if n as u64 > MAX_BATCH_SCRIPT_BYTES {
                return Err("batch script exceeds 16 MiB limit".into());
            }
            tessel_ai::parse_batch_script(&buf).map_err(|e| format!("{e}"))?
        }
        Some(path) => {
            let meta = fs::metadata(path)
                .map_err(|e| format!("failed to inspect batch script '{path}': {e}"))?;
            if meta.len() > MAX_BATCH_SCRIPT_BYTES {
                return Err(format!("batch script '{path}' exceeds 16 MiB limit"));
            }
            let raw = fs::read_to_string(path)
                .map_err(|e| format!("failed to read batch script '{path}': {e}"))?;
            tessel_ai::parse_batch_script(&raw).map_err(|e| format!("{e}"))?
        }
        None => Vec::new(),
    };

    let report = tessel_ai::run_batch(&tessel_ai::BatchConfig {
        open_path: cli.open_path,
        export_dir: cli.export_dir,
        save_path: cli.save_path,
        save_format: cli.save_format,
        export_filename: cli.export_filename,
        export_preset: cli.preset,
        operations,
    })
    .map_err(|e| format!("{e}"))?;

    let json = serde_json::to_string_pretty(&report)
        .map_err(|e| format!("failed to serialize batch report: {e}"))?;
    println!("{json}");
    Ok(())
}

fn init_logging(paths: &AppPaths) -> Option<WorkerGuard> {
    let filter = EnvFilter::try_from_env("TESSEL_LOG")
        .or_else(|_| EnvFilter::try_from_default_env())
        .unwrap_or_else(|_| EnvFilter::new("info"));
    let log_dir = paths
        .log_file
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let _ = fs::create_dir_all(&log_dir);
    let file_prefix = paths
        .log_file
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("tessel.log");
    match tracing_appender::rolling::Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(file_prefix)
        .max_log_files(5)
        .build(&log_dir)
    {
        Ok(file_appender) => {
            let (non_blocking, guard) = tracing_appender::non_blocking(file_appender);
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_target(false)
                .with_ansi(false)
                .with_writer(non_blocking)
                .try_init();
            Some(guard)
        }
        Err(_) => {
            let _ = tracing_subscriber::fmt()
                .with_env_filter(filter)
                .with_target(false)
                .try_init();
            None
        }
    }
}

fn install_panic_hook(paths: &AppPaths) {
    let default_hook = std::panic::take_hook();
    let log_dir = paths
        .log_file
        .parent()
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    std::panic::set_hook(Box::new(move |info| {
        let safe_info = tessel_ai::redact_sensitive_text(&info.to_string());
        let ts = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_secs());
        let report = format!(
            "Tessel crash report\nversion: {}\nos: {}/{}\ntimestamp_utc: {}\npanic: {}\n",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::OS,
            std::env::consts::ARCH,
            ts,
            safe_info
        );
        tracing::error!("fatal panic: {safe_info}");
        let _ = fs::create_dir_all(&log_dir);
        if let Ok(mut f) = fs::File::create(log_dir.join(format!("crash-{ts}.log"))) {
            let _ = f.write_all(report.as_bytes());
        }
        if let Ok(mut f) = fs::File::create(log_dir.join("crash-latest.log")) {
            let _ = f.write_all(report.as_bytes());
        }
        default_hook(info);
    }));
}

#[cfg(test)]
mod batch_cli_tests {
    use super::*;

    #[test]
    fn parse_batch_args_parses_all_flags_and_rejects_unknown() {
        let raw: Vec<String> = vec![
            "--open",
            "in.tessel",
            "--script",
            "ops.json",
            "--export-dir",
            "/tmp/out",
            "--save",
            "out.tessel",
            "--format",
            "asset",
            "--export",
            "hero.glb",
            "--preset",
            "unity",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_batch_args(&raw).unwrap();
        assert_eq!(parsed.open_path, Some(PathBuf::from("in.tessel")));
        assert_eq!(parsed.script_path.as_deref(), Some("ops.json"));
        assert_eq!(parsed.export_dir, PathBuf::from("/tmp/out"));
        assert_eq!(parsed.save_path, Some(PathBuf::from("out.tessel")));
        assert_eq!(parsed.save_format, tessel_ai::BatchSaveFormat::Asset);
        assert_eq!(parsed.export_filename.as_deref(), Some("hero.glb"));
        assert_eq!(parsed.preset, tessel_io::ExportPreset::Unity);
        assert!(!parsed.show_help);

        let eq_fmt = parse_batch_args(&["--format=studio".into()]).unwrap();
        assert_eq!(eq_fmt.save_format, tessel_ai::BatchSaveFormat::Studio);

        assert!(parse_batch_args(&["--format".into(), "invalid".into()]).is_err());

        let bad = vec!["--bogus".to_string()];
        assert!(parse_batch_args(&bad).is_err());
    }

    #[test]
    fn parse_mcp_args_parses_modes_and_export_dir_and_rejects_unknown() {
        let raw: Vec<String> = vec![
            "--export-dir=/tmp/tessel_out",
            "--modes=lowpoly,scene,camera",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let parsed = parse_mcp_args(&raw).unwrap();
        assert_eq!(parsed.export_dir, PathBuf::from("/tmp/tessel_out"));
        assert_eq!(
            parsed.tool_modes,
            vec![
                tessel_ai::ToolMode::LowPoly,
                tessel_ai::ToolMode::Scene,
                tessel_ai::ToolMode::Camera,
            ]
        );
        assert!(!parsed.show_help);

        assert!(parse_mcp_args(&["--modes=nonexistent".into()]).is_err());
        assert!(parse_mcp_args(&["--unknown".into()]).is_err());
        assert!(parse_mcp_args(&["--export-dir".into(), "--modes".into()]).is_err());
        assert!(parse_mcp_args(&["--export-dir=   ".into()]).is_err());
    }
}
